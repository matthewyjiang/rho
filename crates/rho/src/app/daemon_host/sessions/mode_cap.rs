//! A grant's mode cap ([`ModeCap`]): the most permissive mode a session
//! that a line of sessions a linked machine started opens or is prompted
//! in (`docs/mesh.md`). A session that opens above it is put in the most
//! permissive mode it offers within it, or deleted when it offers none, so
//! nothing runs above the cap for a person here. A prompt of a session
//! running above it is refused before its turn starts
//! ([`refuse_above`]), as a person here may have raised it since.

use rho_protocol::{
    self as wire, DeleteWork, ErrorCode, RpcError, SessionChange, SessionConfigureParams,
    SessionDeleteParams, SessionNewResponse,
};

use super::{LoadedSession, Sessions};
use crate::{caller_context::ModeCap, permission::PermissionMode};

impl Sessions {
    /// Puts `opened`, a session just opened under `cap`, in a mode within
    /// it, when it opened in a more permissive one; deletes it, stopping
    /// whatever it runs, when it offers none, and refuses the open.
    pub(super) async fn hold_to_cap(
        &self,
        opened: &mut SessionNewResponse,
        cap: ModeCap,
    ) -> Result<(), RpcError> {
        let mode = &opened.options.permission_mode;
        let lowered = match within_cap(mode.current, &mode.available, cap) {
            Ok(None) => return Ok(()),
            Ok(Some(lowered)) => Ok(lowered),
            Err(Unoffered) => Err(RpcError::new(
                ErrorCode::SessionOpenFailed,
                format!(
                    "could not open the session: it would open in a mode more permissive than {}, the most its grant allows, and offers none within it",
                    cap.0.as_str()
                ),
            )),
        };
        let configured = match lowered {
            Ok(mode) => {
                self.configure(SessionConfigureParams {
                    session: opened.session.clone(),
                    change: SessionChange::PermissionMode { mode },
                })
                .await
            }
            Err(error) => Err(error),
        };
        match configured {
            Ok(configured) => {
                opened.options = configured.options;
                Ok(())
            }
            Err(error) => {
                // Left loaded, it would run above the cap for a person
                // here. Nothing has prompted it, but whatever it runs stops
                // with it.
                let deleted = self
                    .delete(SessionDeleteParams {
                        session: opened.session.clone(),
                        unless_attached: false,
                        work: DeleteWork::Stop,
                    })
                    .await;
                if let Err(failed) = deleted {
                    tracing::warn!(
                        session = %opened.session,
                        "could not delete a session that opened above its grant's mode: {}",
                        failed.message
                    );
                }
                Err(error)
            }
        }
    }
}

/// Refuses a turn of `session` under a grant whose mode cap is `cap` while
/// the session runs in a more permissive mode, or in one this rho cannot
/// read.
pub(super) fn refuse_above(session: &LoadedSession, cap: ModeCap) -> Result<(), RpcError> {
    let current = session.feed.options().permission_mode.current;
    match PermissionMode::try_from(current) {
        Ok(mode) if cap.allows(mode) => Ok(()),
        Ok(mode) => Err(RpcError::new(
            ErrorCode::InvalidParams,
            format!(
                "session {} runs in {}, more permissive than the {} its prompter's grant allows",
                session.id,
                mode.as_str(),
                cap.0.as_str()
            ),
        )),
        Err(_) => Err(RpcError::new(
            ErrorCode::InvalidParams,
            format!(
                "session {} runs in a permission mode this rho does not know",
                session.id
            ),
        )),
    }
}

/// A session offers no mode within the cap.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Unoffered;

/// The mode a session opened in `current`, offering `available`, is put in
/// to run within `cap`: none when `current` already is, else the most
/// permissive of `available` within it. A mode this rho does not know
/// counts as above any cap.
pub(super) fn within_cap(
    current: wire::PermissionMode,
    available: &[wire::PermissionMode],
    cap: ModeCap,
) -> Result<Option<wire::PermissionMode>, Unoffered> {
    let allowed = |mode| {
        PermissionMode::try_from(mode)
            .ok()
            .filter(|&mode| cap.allows(mode))
    };
    if allowed(current).is_some() {
        return Ok(None);
    }
    available
        .iter()
        .filter_map(|&mode| Some((allowed(mode)?.restrictiveness_rank(), mode)))
        .max_by_key(|&(rank, _)| rank)
        .map(|(_, mode)| Some(mode))
        .ok_or(Unoffered)
}

#[cfg(test)]
#[path = "mode_cap_tests.rs"]
mod tests;
