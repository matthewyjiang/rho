//! A grant's mode cap ([`ModeCap`]): the most permissive mode a session
//! that a line of sessions a linked machine started opens or is prompted
//! in (`docs/mesh.md`). A session asked to open above it is refused
//! ([`refuse_asked`]); one that would open above it otherwise is put in
//! the most permissive mode it offers within it, or refused, and so deleted
//! ([`Sessions::discard_opened`]), when it offers none, so nothing runs
//! above the cap for a person here. A prompt of a session running above it
//! is refused before its turn starts ([`refuse_above`]), as a person here
//! may have raised it since. So is a steer of its turn
//! ([`refuse_running_above`]). A mode a linked machine asks a session to open
//! in, within the cap, is held to the mode the session opens in
//! ([`Sessions::hold_to_asked`]), as a linked machine changes no session's
//! mode.

use rho_protocol::{
    self as wire, DeleteWork, ErrorCode, RpcError, SessionChange, SessionConfigureParams,
    SessionDeleteParams, SessionNewResponse,
};
use rho_sdk::SessionId;

use super::{hold::Hold, LoadedSession, SessionLimit, Sessions, TurnSlot};
use rho_other_agents::{grant_limits::ModeCap, permission::PermissionMode};

/// Whose cap a linked machine's limit is, as a refusal names it.
pub(super) const THIS_MACHINE: &str = "this machine";

/// Whose cap a prompt or steer carries, as a refusal names it.
const PROMPTERS_GRANT: &str = "its prompter's grant";

impl Sessions {
    /// Puts `opened`, a session just opened under `cap`, in a mode within
    /// it, when it opened in a more permissive one, or refuses the open when
    /// it offers none. The caller deletes a refused one
    /// ([`Self::discard_opened`]).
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
        opened.options = configured?.options;
        Ok(())
    }

    /// Puts `opened`, a session a linked machine just opened asking for
    /// `asked`, within its grant's cap already ([`refuse_asked`]), in
    /// exactly `asked`. A linked machine changes no session's mode here, so
    /// a mode more permissive than the one the session opened in is
    /// `InvalidParams`, as is any when this rho cannot read that one; one
    /// the session's runtime does not take is `SessionOpenFailed`, though a
    /// client's own asked mode gets `PermissionModeUnsupported`
    /// (`open_failed::ModeUnsupported`). The caller deletes a refused one
    /// ([`Self::discard_opened`]).
    pub(super) async fn hold_to_asked(
        &self,
        opened: &mut SessionNewResponse,
        asked: PermissionMode,
    ) -> Result<(), RpcError> {
        let current = opened.options.permission_mode.current;
        let looser = match PermissionMode::try_from(current) {
            Ok(current) if asked == current => return Ok(()),
            Ok(current) if asked.restrictiveness_rank() < current.restrictiveness_rank() => None,
            Ok(current) => Some(format!("the {} it opens in here", current.as_str())),
            Err(_) => Some("the mode it opens in here, which this rho does not know".to_owned()),
        };
        let refused = match looser {
            Some(opens_in) => RpcError::new(
                ErrorCode::InvalidParams,
                format!(
                    "could not open the session in {}: a linked machine may not open one in a more permissive mode than {opens_in}",
                    asked.as_str()
                ),
            ),
            None => match self
                .configure(SessionConfigureParams {
                    session: opened.session.clone(),
                    change: SessionChange::PermissionMode {
                        mode: asked.into(),
                    },
                })
                .await
            {
                Ok(configured) => {
                    opened.options = configured.options;
                    return Ok(());
                }
                Err(error) => RpcError::new(
                    ErrorCode::SessionOpenFailed,
                    format!(
                        "could not open the session in {}: {}",
                        asked.as_str(),
                        error.message
                    ),
                ),
            },
        };
        Err(refused)
    }

    /// Deletes `opened`, a session just opened that is not to be, as one in a
    /// mode it may not run in: left loaded, it would run in it for a person here. Nothing has
    /// prompted it, but whatever it runs stops with it. Whether it is gone.
    pub(super) async fn discard_opened(&self, opened: &wire::SessionId) -> bool {
        let deleted = self
            .delete(SessionDeleteParams {
                session: opened.clone(),
                unless_attached: false,
                work: DeleteWork::Stop,
            })
            .await;
        if let Err(failed) = &deleted {
            tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::mode_cap",
                session = %opened,
                "could not delete a session that is not to be: {}",
                failed.message
            );
        }
        deleted.is_ok()
    }
}

/// Why `session` may not run under the mode cap `cap`, which `set_by`
/// names: it runs in a more permissive mode, as after a person here raised
/// it, or in one this rho cannot read; `None` while it runs within it. The
/// one check of a session's mode against a cap, a linked machine's limit's
/// included.
pub(super) fn above_cap(session: &LoadedSession, cap: ModeCap, set_by: &str) -> Option<String> {
    let current = session.feed.options().permission_mode.current;
    match PermissionMode::try_from(current) {
        Ok(mode) if cap.allows(mode) => None,
        Ok(mode) => Some(above(&session.id, mode, cap, set_by)),
        Err(_) => Some(format!(
            "session {} runs in a permission mode this rho does not know",
            session.id
        )),
    }
}

/// That session `id` runs in `mode`, above the `cap` `set_by` names.
fn above(id: &SessionId, mode: PermissionMode, cap: ModeCap, set_by: &str) -> String {
    format!(
        "session {id} runs in {}, more permissive than the {} {set_by} allows",
        mode.as_str(),
        cap.0.as_str()
    )
}

/// What a prompt of session `id`, which is not loaded and was last in
/// `mode`, is refused with before it reopens the session, under `cap`, its
/// grant's, and `limit`, its linked machine's. Refused only afterwards
/// ([`refuse_above`]), it would leave the session open, taking turns the
/// daemon starts in that mode. A session whose file keeps no settings opens
/// in the config's mode instead, which only that later check sees.
pub(super) fn refuse_closed_above(
    id: &SessionId,
    ModeCap(mode): ModeCap,
    cap: ModeCap,
    limit: Option<&SessionLimit>,
) -> Result<(), RpcError> {
    if let Some(limit) = limit {
        let machines = ModeCap(limit.max_mode);
        if !machines.allows(mode) {
            return Err(limit.refused(above(id, mode, machines, THIS_MACHINE)));
        }
    }
    if cap.allows(mode) {
        return Ok(());
    }
    Err(RpcError::new(
        ErrorCode::InvalidParams,
        above(id, mode, cap, PROMPTERS_GRANT),
    ))
}

/// Refuses `asked`, the mode a new session's `rho/session/new` asks it to
/// open in, when it is more permissive than `cap`, the cap of the grant it
/// opens under: no caller opens a session above the cap its line runs
/// under, as none prompts one there ([`above_cap`]).
pub(super) fn refuse_asked(asked: PermissionMode, cap: ModeCap) -> Result<(), RpcError> {
    if cap.allows(asked) {
        return Ok(());
    }
    Err(RpcError::new(
        ErrorCode::InvalidParams,
        format!(
            "could not open the session in {}: it is more permissive than the {} its grant allows",
            asked.as_str(),
            cap.0.as_str()
        ),
    ))
}

/// Refuses a turn of `session`, whose turn lock `turn` is, under a grant
/// whose mode cap is `cap`, while the session runs above it
/// ([`above_cap`]), or may yet ([`settled_mode`]).
pub(super) fn refuse_above(
    session: &LoadedSession,
    turn: &TurnSlot,
    cap: ModeCap,
) -> Result<(), RpcError> {
    refuse_running_above(session, cap)?;
    settled_mode(session, turn)
}

/// Refuses a message to `session` under a grant whose mode cap is `cap`
/// while the session runs above it ([`above_cap`]). Enough for a steer
/// staged under the same hold of the turn lock: a change queued on the
/// session applies between turns. A turn itself changes mode only as a
/// person approves its plan, which the session shows under that same lock
/// before telling the agent; an earlier steer is one the turn already held.
pub(super) fn refuse_running_above(session: &LoadedSession, cap: ModeCap) -> Result<(), RpcError> {
    match above_cap(session, cap, PROMPTERS_GRANT) {
        Some(why) => Err(RpcError::new(ErrorCode::InvalidParams, why)),
        None => Ok(()),
    }
}

/// Busy while a change queued on `session`, whose turn lock `turn` is, may
/// yet raise the mode a turn would run in: a prompt sent again once the
/// change is applied is admitted or refused as the mode then is.
pub(super) fn settled_mode(session: &LoadedSession, turn: &TurnSlot) -> Result<(), RpcError> {
    match turn.hold {
        Some(Hold::Configuring { .. }) => Err(RpcError::new(
            ErrorCode::SessionBusy,
            format!(
                "a change to session {}'s settings is under way; prompt again once it is applied",
                session.id
            ),
        )),
        Some(Hold::Marking) => Err(super::hold::marking()),
        Some(Hold::Deleting) | None => Ok(()),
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
