//! What `rho update --check` reports: the latest release and how `rho update`
//! would install it, found without installing anything or touching the
//! daemon. Desktop clients ask for it, locally or over ssh, to offer an
//! update.

use rho_sessions::config::Releases;
use serde::Serialize;

use super::{install_script_ref, By, InstallMethod, Lookups, UpdateInfo};

/// The report `rho update --check --json` prints, which the daemon also
/// answers `rho/daemon/update/check` with
/// (`app::daemon_host::machine_update`). Clients such as rho-ui parse
/// these field names, so keep them stable.
#[derive(Debug, Serialize)]
pub struct UpdateCheck {
    pub current: String,
    /// The latest release's version, without the tag prefix.
    pub latest: String,
    pub(crate) update_available: bool,
    pub method: InstallMethod,
    /// The command `rho update` runs for `method`, or prints for a person
    /// to run, as for most Cargo installs. On Windows, where `rho update`
    /// replaces an install script's rho itself and prints the command for
    /// the other methods, the command that updates by hand.
    /// `null` with no update, as `rho update` then resolves none either.
    pub command: Option<String>,
    /// The update cannot finish unattended, so a client should run it in a
    /// terminal rather than in the background: `rho update` for `rho
    /// update --check`, the daemon's update for `rho/daemon/update/check`.
    /// The two differ for a Scoop install on Windows, which only the
    /// daemon updates.
    pub needs_terminal: bool,
    /// The releases `latest` is the newest of.
    pub channel: Releases,
}

impl UpdateCheck {
    /// The report of `update` for a rho installed by `method`, updated
    /// `by`, whose command names what `lookups` find. Fails when an update
    /// is available but the command cannot be resolved, as `rho update`
    /// would.
    pub fn new(
        update: UpdateInfo,
        method: InstallMethod,
        by: By,
        lookups: &Lookups,
    ) -> anyhow::Result<Self> {
        let update_available = update.is_available();
        let UpdateInfo {
            latest_tag,
            latest_version,
            current_version,
            target,
        } = update;
        Ok(Self {
            current: current_version,
            latest: latest_version,
            update_available,
            method,
            command: update_available
                .then(|| method.update_command_in(&install_script_ref(latest_tag), lookups))
                .transpose()?,
            needs_terminal: method.needs_terminal(by),
            channel: target.releases(),
        })
    }
}

#[cfg(test)]
#[path = "update_check_tests.rs"]
mod tests;
