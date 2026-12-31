//! What stands in for `shared_checks` beside a daemon of rho 3.34 or earlier, which
//! can't say what a restore allows and doesn't check what the person saw: a
//! sentence that hedges, and a second reading just before the call.

// NEXT_MAJOR(rho-protocol): remove this module with the SharedChecks gate.

use rho_protocol::{
    methods::{SharedGet, SharedGetParams, SharedSettings},
    Client, SettingKey,
};

use super::{
    labels::MODE,
    steps::SyncError,
    view::{Setting, View},
};
use rho_other_agents::permission::PermissionMode;

impl View {
    /// All that can be said of a restore: `None` where the mode can't loosen
    /// to Bypass, as the machine is in it or syncing never settled its mode.
    /// It may also be said where nothing was replaced.
    pub(super) fn may_restore_bypass(&self) -> Option<String> {
        // While the settings can't be read, it may.
        if let Some(mode) = self.holding(&SettingKey::new(MODE)) {
            let here = mode.item.local.as_ref()?;
            let settled_here = here.revision.is_some();
            if !settled_here || self.labels.mode(&here.value) == Some(PermissionMode::Bypass) {
                return None;
            }
        }
        let (bypass, allows) = (
            PermissionMode::Bypass.label(),
            PermissionMode::Bypass.description(),
        );
        Some(format!(
            "If syncing replaced {bypass} here, it may come back. {bypass}: {allows}"
        ))
    }
}

/// Refuses a restore that was said to allow nothing, once it may bring back
/// Bypass: a stricter mode from another machine takes effect unasked.
pub(super) async fn still_restores_nothing(client: &Client) -> Result<(), SyncError> {
    let now = View::read(client).await?;
    if let Some(why) = now.unreadable() {
        return Err(why.into());
    }
    match now.may_restore_bypass() {
        Some(_) => Err(SyncError::RestoreChanged),
        None => Ok(()),
    }
}

/// Refuses a change for all once `setting` isn't as the person saw it: a
/// value kept here since then adds no count that would tell the daemon.
pub(super) async fn still_as_seen(client: &Client, setting: &Setting) -> Result<(), SyncError> {
    let now = client
        .request::<SharedGet>(&SharedGetParams::default())
        .await?;
    match &now.settings {
        SharedSettings::Available { items } if items.contains(&setting.item) => Ok(()),
        _ => Err(SyncError::Changed),
    }
}
