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
use crate::{
    app::{
        daemon_host::sessions::{
            acp_turns::AcpTurns, configure::Counted, options::available_auths, LoadedSession,
            Sessions,
        },
        session_runtime::SessionRuntime,
    },
    caller_context::ModeCap,
    permission::PermissionMode,
};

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

impl Queue {
    /// `setting` waits for its turn, saved before this returns while any
    /// message waits.
    pub(in crate::app::daemon_host::sessions) fn setting_waits(
        &self,
        setting: &Arc<SessionChange>,
    ) -> io::Result<()> {
        self.try_edit(|state| state.settings.push(Arc::clone(setting)))
    }

    /// `setting` applied, or never will.
    pub(in crate::app::daemon_host::sessions) fn setting_done(&self, setting: &Arc<SessionChange>) {
        self.edit(|state| state.settings.retain(|waits| !Arc::ptr_eq(waits, setting)));
    }

    pub(super) fn settings_wait(&self) -> bool {
        !self.lock().settings.is_empty()
    }

    /// A plan its person approved set the mode, which drops the ones chosen
    /// before.
    pub(in crate::app::daemon_host::sessions) fn mode_overtaken(&self) {
        self.edit(|state| {
            state
                .settings
                .retain(|waits| !matches!(**waits, SessionChange::PermissionMode { .. }));
        });
    }

    /// The settings the last daemon left, once.
    fn take_left(&self) -> Vec<Arc<SessionChange>> {
        std::mem::take(&mut self.lock().settings_left)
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
        let config = self.config_for_permission_change().await;
        runtime.reapply_permission_mode(mode, &config).await?;
        self.keep_config(config);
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
        turns.set_permission_mode(mode)?;
        let config = self.config_for_permission_change().await;
        turns.reapply_served_mode((*config).clone()).await;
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
            tracing::error!(session = %id, %error, "could not save a setting for the next daemon");
        }
    }

    /// Applies the settings the last daemon left in `session`'s queue, in
    /// the order they were chosen, ahead of any turn. Call before the
    /// session is added.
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
            for (setting, counted) in counted {
                let applied = match counted {
                    Ok(counted) => sessions.apply_counted(&session, counted).await.map(drop),
                    Err(error) => Err(error),
                };
                sessions.setting_ended(&session.id, &setting, applied.err().as_ref());
            }
        });
    }

    /// `setting` of session `id` applied, or did not for `error`, which
    /// holds the messages that waited for it. One the daemon's end cut off
    /// stays for the next daemon.
    pub(in crate::app::daemon_host::sessions) fn setting_ended(
        &self,
        id: &SessionId,
        setting: &Arc<SessionChange>,
        error: Option<&RpcError>,
    ) {
        if let Some(error) = error {
            if error.error_code() == Some(ErrorCode::DaemonStopping) {
                return;
            }
            let problem = format!("a setting did not apply: {}", error.message);
            self.hold_queue_of(id, Some(problem));
        }
        if let Some(queue) = self.queues.existing(id) {
            queue.setting_done(setting);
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
