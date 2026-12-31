//! Settings that wait behind a turn, as `rho/session/configure` leaves
//! them, kept with the messages they were chosen before or for. No message
//! starts while one waits, so none runs with more than its person chose: not
//! when the setting turns out not to apply, which holds the queue, nor in a
//! daemon started since, which applies what waited before any turn. A
//! message whose turn waits for a slot takes a stricter mode chosen
//! meanwhile as it gets one.

use std::{io, sync::Arc};

use rho_protocol::{ErrorCode, RpcError, SessionChange};
use rho_sdk::SessionId;

use super::Queue;
use crate::app::daemon_host::sessions::{
    acp_turns::AcpTurns, configure::Counted, options::available_auths, LoadedSession, Sessions,
};
use rho_other_agents::{grant_limits::ModeCap, permission::PermissionMode};
use rho_sessions::app::session_runtime::SessionRuntime;

/// `change`, if it is a setting a later daemon can apply: not one that ends
/// with the loaded session or depends on its last turn, nor an edit to the
/// conversation, which would be made twice when its client asks again.
pub(in crate::app::daemon_host::sessions) fn setting(
    change: &SessionChange,
) -> Option<Arc<SessionChange>> {
    match change {
        SessionChange::Model { .. }
        | SessionChange::Reasoning { .. }
        | SessionChange::FastMode { .. }
        | SessionChange::PermissionMode { .. }
        | SessionChange::RuntimeOptions { .. } => Some(Arc::new(change.clone())),
        _ => None,
    }
}

/// A setting sent to a session, from its request to its end. Dropped without
/// one, as by a panic, it did not apply.
pub(in crate::app::daemon_host::sessions) struct SettingWaits<'a> {
    sessions: &'a Sessions,
    session: SessionId,
    setting: Arc<SessionChange>,
    ended: bool,
}

impl<'a> SettingWaits<'a> {
    pub(in crate::app::daemon_host::sessions) fn of(
        sessions: &'a Sessions,
        session: SessionId,
        setting: Arc<SessionChange>,
    ) -> Self {
        Self {
            sessions,
            session,
            setting,
            ended: false,
        }
    }

    /// It waits behind the turn of the session whose `queue` this is, saved
    /// before this returns while any message waits.
    pub(in crate::app::daemon_host::sessions) fn join(
        &self,
        queue: &Queue,
    ) -> Result<(), RpcError> {
        queue.setting_waits(&self.setting).map_err(|error| {
            RpcError::new(
                ErrorCode::InternalError,
                format!("could not save the setting: {error}"),
            )
        })
    }

    /// It applied, or did not for `error`.
    pub(in crate::app::daemon_host::sessions) fn ended(mut self, error: Option<&RpcError>) {
        self.ended = true;
        let Self {
            sessions,
            session,
            setting,
            ..
        } = &self;
        sessions.setting_ended(session, setting, error);
    }
}

impl Drop for SettingWaits<'_> {
    fn drop(&mut self) {
        // The next daemon applies one this daemon's end cut off.
        if self.ended || self.sessions.stopping.is_cancelled() {
            return;
        }
        let error = RpcError::new(ErrorCode::InternalError, "it was cut short");
        let Self {
            sessions,
            session,
            setting,
            ..
        } = &*self;
        sessions.setting_ended(session, setting, Some(&error));
    }
}

impl Queue {
    /// `setting` waits for its turn, saved before this returns while any
    /// message waits.
    fn setting_waits(&self, setting: &Arc<SessionChange>) -> io::Result<()> {
        self.try_edit(|state| state.settings.push(Arc::clone(setting)))
    }

    /// `setting` applied, or never will for `problem`, which holds what
    /// waits. In one step, so no message joins in between and runs.
    fn setting_done(&self, setting: &Arc<SessionChange>, problem: Option<String>) {
        self.edit(|state| {
            state.settings.retain(|waits| !Arc::ptr_eq(waits, setting));
            if problem.is_some() {
                state.hold(problem);
            }
        });
    }

    pub(super) fn settings_wait(&self) -> bool {
        !self.lock().settings.is_empty()
    }

    /// A plan its person approved set the mode, which drops the ones chosen
    /// before.
    pub(in crate::app::daemon_host::sessions) fn mode_overtaken(&self) {
        self.edit(|state| {
            // The session is loaded, so none is left of the last daemon.
            debug_assert_eq!(state.settings_left, 0);
            state
                .settings
                .retain(|waits| !matches!(**waits, SessionChange::PermissionMode { .. }));
        });
    }

    /// The settings the last daemon left, once.
    fn take_left(&self) -> Vec<Arc<SessionChange>> {
        let _saving = self.saving();
        let mut state = self.lock();
        let left = std::mem::take(&mut state.settings_left);
        state.settings[..left].to_vec()
    }
}

impl LoadedSession {
    /// The permission mode that waits, when it is stricter than the one the
    /// session is in.
    fn stricter_mode(&self) -> Option<PermissionMode> {
        let state = self.queue.lock();
        let chosen = state
            .settings
            .iter()
            .rev()
            .find_map(|waits| match **waits {
                SessionChange::PermissionMode { mode } => Some(mode),
                _ => None,
            })?;
        drop(state);
        let current = PermissionMode::try_from(self.feed.options().permission_mode.current).ok()?;
        let chosen = PermissionMode::try_from(chosen).ok()?;
        (!ModeCap(chosen).allows(current)).then_some(chosen)
    }

    /// Puts the session in a stricter mode chosen while its turn, which has
    /// yet to begin, waited for a slot. The change itself, which waits for
    /// the turn's end as any does, then finds the mode set.
    pub(in crate::app::daemon_host::sessions) async fn take_stricter_mode(
        &self,
        runtime: &mut SessionRuntime,
    ) -> anyhow::Result<()> {
        let Some(mode) = self.stricter_mode() else {
            return Ok(());
        };
        self.set_mode(runtime, mode).await?;
        let auths = available_auths(runtime.credentials()).await;
        self.refresh_options(runtime, &auths);
        Ok(())
    }

    /// [`Self::take_stricter_mode`] for a session another runtime's agent
    /// runs.
    pub(in crate::app::daemon_host::sessions) async fn take_agents_stricter_mode(
        &self,
        turns: &mut AcpTurns,
    ) -> anyhow::Result<()> {
        let Some(mode) = self.stricter_mode() else {
            return Ok(());
        };
        self.set_agent_mode(turns, mode).await?;
        self.update_options(turns.options());
        Ok(())
    }
}

impl Sessions {
    /// Keeps `setting`, sent while the daemon stops, for the next one, if a
    /// message of session `id` waits for it too.
    pub(in crate::app::daemon_host::sessions) fn leave_setting(
        &self,
        id: &SessionId,
        setting: &Arc<SessionChange>,
    ) {
        let Some(queue) = self.queues.existing(id) else {
            return;
        };
        if let Err(error) = queue.setting_waits(setting) {
            tracing::error!(target: "rho_coding_agent::app::daemon_host::sessions::queue::settings", session = %id, %error, "could not save a setting for the next daemon");
        }
    }

    /// Applies the settings the last daemon left in `session`'s queue, in
    /// the order they were chosen, ahead of any turn. Call before the
    /// session is added: it takes the session's turn lock, which nothing
    /// else can hold yet, though the loaded sessions' lock is held.
    pub(in crate::app::daemon_host::sessions) fn apply_settings_left(
        &self,
        session: &Arc<LoadedSession>,
    ) {
        let left = session.queue.take_left();
        let Some(sessions) = self.myself.upgrade().filter(|_| !left.is_empty()) else {
            return;
        };
        let counted: Vec<_> = left
            .into_iter()
            .map(|setting| {
                let counted = Counted::join(session, (*setting).clone());
                (setting, counted)
            })
            .collect();
        let session = Arc::clone(session);
        tokio::spawn(async move {
            // All of them first, so a panic in one ends those after it too.
            let counted: Vec<_> = counted
                .into_iter()
                .map(|(setting, counted)| {
                    let waits = SettingWaits::of(&sessions, session.id.clone(), setting);
                    (waits, counted)
                })
                .collect();
            for (waits, counted) in counted {
                let applied = match counted {
                    Ok(counted) => sessions.apply_counted(&session, counted).await.map(drop),
                    Err(error) => Err(error),
                };
                waits.ended(applied.as_ref().err());
            }
        });
    }

    /// `setting` of session `id` applied, or did not for `error`, which
    /// holds the messages that waited for it. One the daemon's end cut off
    /// stays for the next daemon.
    fn setting_ended(
        &self,
        id: &SessionId,
        setting: &Arc<SessionChange>,
        error: Option<&RpcError>,
    ) {
        let problem = match error.and_then(RpcError::error_code) {
            Some(ErrorCode::DaemonStopping) => return,
            // Nothing joined the queue before reopen. A refused mode still
            // holds it so saved work cannot start under wider permissions.
            Some(ErrorCode::SessionNotLoaded) => {
                if !matches!(**setting, SessionChange::PermissionMode { .. }) {
                    return;
                }
                Some("Held after a permission change was refused.".into())
            }
            _ => error.map(|error| format!("a setting did not apply: {}", error.message)),
        };
        if let Some(queue) = self.queues.existing(id) {
            self.may_hold(id, || {
                self.change_queue_of(id, &queue, |queue| queue.setting_done(setting, problem));
            });
        }
        let session = self.loaded().get(id).cloned();
        if let Some(session) = session {
            session.look_at_queue();
        }
    }
}

#[cfg(test)]
#[path = "settings_tests.rs"]
mod tests;
