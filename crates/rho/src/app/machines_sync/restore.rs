//! Leaving, and putting back what syncing replaced here: what a person reads
//! before the yes, and the call that holds the daemon to it.

use rho_protocol::{
    methods::{SharedMoved, SharedSettings, SharedStop, SharedStopParams, SharedUnavailable},
    Client, ErrorCode,
};

use super::{
    steps::{daemon_checks, SyncError},
    unchecked,
    view::{Unreadable, View},
};

const UNREADABLE: &str = "config.toml can't be read";

/// How a person stops syncing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Stop {
    /// Ask every other machine that syncs to stop too, each once it is
    /// connected. They keep their settings.
    pub(crate) everywhere: bool,
    /// Put back the values that syncing replaced here. Values given to other
    /// machines stay there.
    pub(crate) restore: bool,
}

/// Why a person can't be offered [`Stop::restore`] now.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum NoRestore {
    #[error("previous settings can be restored for 7 days after syncing starts")]
    Expired,
    #[error(transparent)]
    Unreadable(Unreadable),
    /// It allows something this rho has no name for.
    #[error("this rho must be updated to say what a restore allows")]
    UpdateRequired,
}

impl View {
    /// What [`Stop::restore`] allows here that isn't allowed now, a sentence
    /// for each, to be read before the yes. [`stop`] holds the daemon to it.
    pub(crate) fn restore(&self) -> Result<Vec<String>, NoRestore> {
        if !self.setup.can_undo {
            return Err(NoRestore::Expired);
        }
        if !self.checks {
            return Ok(self.may_restore_bypass().into_iter().collect());
        }
        if let Some(why) = self.unreadable() {
            return Err(NoRestore::Unreadable(why));
        }
        (self.setup.restore.as_ref())
            .and_then(|restore| {
                (restore.allows.iter())
                    .map(|effect| self.labels.restores(effect))
                    .collect()
            })
            .ok_or(NoRestore::UpdateRequired)
    }

    /// Why the settings can't be read, to someone who isn't sharing any.
    pub(super) fn unreadable(&self) -> Option<Unreadable> {
        match &self.setup.settings {
            SharedSettings::Unavailable {
                reason: SharedUnavailable::Unreadable { .. },
            } => Some(Unreadable::Broken(UNREADABLE.to_owned())),
            _ => self.settings().err(),
        }
    }
}

/// Stops syncing, leaving every link as it is: the labels of the settings
/// [`Stop::restore`] did not restore. A restore that would allow anything but
/// what [`View::restore`] said does nothing.
pub(crate) async fn stop(
    client: &Client,
    view: &View,
    how: Stop,
) -> Result<Vec<String>, SyncError> {
    let writer = view.setup.writer.clone().ok_or(SyncError::NotSyncing)?;
    let mut params = SharedStopParams::new(writer);
    params.undo = how.restore;
    if how.restore {
        let said = view.restore()?;
        // Another daemon by now, which was asked something else.
        if view.checks != daemon_checks(client) {
            return Err(SyncError::RestoreChanged);
        }
        params.allows = view.setup.restore.as_ref().map(|r| r.allows.clone());
        if !view.checks && said.is_empty() {
            unchecked::still_restores_nothing(client).await?;
        }
    }
    if how.everywhere {
        params.stop_others = (view.setup.machines.iter())
            .map(|other| other.writer.clone())
            .filter(|other| other.machine != view.this_machine.id)
            .collect();
    }
    let stopped = match client.request::<SharedStop>(&params).await {
        Ok(stopped) => stopped,
        Err(error) => return Err(refused(error.into())),
    };
    let skipped = stopped.skipped.iter();
    Ok(skipped.map(|item| view.labels.label(item)).collect())
}

/// Why the daemon refused to stop, to someone who isn't sharing any setting.
fn refused(error: SyncError) -> SyncError {
    if error.moved() == Some(SharedMoved::Allows) {
        return SyncError::RestoreChanged;
    }
    match &error {
        SyncError::Daemon(daemon) if daemon.error_code() == Some(ErrorCode::ConfigInvalid) => {
            Unreadable::Broken(UNREADABLE.to_owned()).into()
        }
        _ => error,
    }
}
