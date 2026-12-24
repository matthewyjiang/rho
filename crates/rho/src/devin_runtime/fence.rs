//! Devin's fence: the permission modes a run may take.
//!
//! A Devin Cloud session runs every tool on its own VM and sends no
//! permission request, and it advertises no mode Rho could pin (recorded
//! with Devin CLI 3000.16.16). Rho can neither narrow what it does nor put
//! a person in front of a call, so only Bypass describes a run truthfully;
//! every other mode is refused. A permission request that does arrive is
//! rejected ([`super::policy`]).

use crate::permission::PermissionMode;

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum DevinFenceError {
    #[error(
        "devin agents run only in Bypass, not {0}: Devin runs every tool on its own cloud VM and asks no permission, so Rho cannot fence or approve its tool calls"
    )]
    BypassOnly(PermissionMode),
}

/// Admit `mode` for a Devin run: Bypass alone.
pub(crate) fn admit(mode: PermissionMode) -> Result<(), DevinFenceError> {
    match mode {
        PermissionMode::Bypass => Ok(()),
        PermissionMode::Plan
        | PermissionMode::Auto
        | PermissionMode::AllowEdits
        | PermissionMode::Supervised => Err(DevinFenceError::BypassOnly(mode)),
    }
}
