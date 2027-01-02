//! Which releases an update takes: the ones this machine follows, its
//! `behavior.releases`, or the ones a person switches it to. Only a switch
//! back from a beta to Stable ever installs an older rho.
//!
//! Stable is saved before it is installed and the beta after, so that a
//! switch that ends halfway never leaves a stable rho whose next update
//! installs a beta nobody asked for.
//!
//! The choice of the beta ends with it: an update from a beta to a stable
//! release saves Stable, so the betas of the version after that are another
//! choice.

use std::path::Path;

use anyhow::Context;
use rho_daemon_link::{daemon::probe_version, version::is_prerelease};
use rho_sessions::config::{Config, Releases};

use super::{InstallMethod, Report};

/// How to get the beta with an install method that has only Stable.
const SWITCHING_DOCS: &str =
    "https://matthewyjiang.github.io/rho/installation#switching-from-a-package-manager";

/// The releases an update takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// The ones this machine follows.
    Follow(Releases),
    /// The ones a person switches this machine to.
    Switch(Releases),
}

/// What a switch had to install.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Switched {
    /// It installed the newest release.
    Installed,
    /// A person installs it, with the command they were given.
    ByHand,
    /// No release is newer than the rho that runs.
    NothingNewer,
}

impl Target {
    /// What this machine's rho, installed by `method`, follows.
    pub fn followed(method: InstallMethod) -> Self {
        Self::Follow(match saved() {
            Releases::Beta if method.has_beta() => Releases::Beta,
            Releases::Beta | Releases::Stable => Releases::Stable,
        })
    }

    /// What a check looks up: what `switch` would install, or what this
    /// machine follows. Where `method` has no beta, that is Stable, which
    /// the check then says.
    pub fn checked(switch: Option<Releases>, method: InstallMethod) -> Self {
        match switch {
            Some(Releases::Beta) if !method.has_beta() => Self::Follow(Releases::Stable),
            Some(releases) => Self::Switch(releases),
            None => Self::followed(method),
        }
    }

    /// Starts a switch to `releases`, which [`finish_switch`] ends: Stable is
    /// saved already. Fails where `method` does not have them, or the choice
    /// can't be kept, before anything is installed.
    pub fn start_switch(releases: Releases, method: InstallMethod) -> anyhow::Result<Self> {
        Self::start_switch_in(&Config::default_path()?, releases, method)
    }

    fn start_switch_in(
        config: &Path,
        releases: Releases,
        method: InstallMethod,
    ) -> anyhow::Result<Self> {
        if releases == Releases::Beta && !method.has_beta() {
            anyhow::bail!("{}", only_stable(method));
        }
        match releases {
            Releases::Stable => save(config, releases).context(
                "could not save that this machine follows Stable, so nothing was changed",
            )?,
            Releases::Beta => {
                load(config)?;
            }
        }
        Ok(Self::Switch(releases))
    }

    pub fn releases(self) -> Releases {
        match self {
            Self::Follow(releases) | Self::Switch(releases) => releases,
        }
    }

    /// Ends the update that took rho `from` to `to`, saving Stable where that
    /// ended the beta this machine follows, and says so to `report`. The
    /// update is done by then, so a choice that can't be saved only warns.
    pub fn finish_update(self, from: &str, to: &str, report: &mut impl Report) {
        if !self.ends_beta(from, to) {
            return;
        }
        match Config::default_path().and_then(|path| save(&path, Releases::Stable)) {
            Ok(()) => report.say(following(Releases::Stable)),
            Err(error) => report.warn(&format!(
                "warning: could not save the switch back to Stable; run `rho update --stable` to finish it ({error:#})"
            )),
        }
    }

    /// Whether the update that took rho `from` to `to` ends the beta. One of
    /// a stable rho doesn't: its person still waits for the first beta.
    fn ends_beta(self, from: &str, to: &str) -> bool {
        self == Self::Follow(Releases::Beta) && is_prerelease(from) && !is_prerelease(to)
    }

    /// Whether an update of rho `current` goes on when the newest release
    /// can't be looked up. The command it then runs installs the latest
    /// stable one, which is older than a beta.
    pub(super) fn updates_blindly(self, current: &str) -> bool {
        self == Self::Follow(Releases::Stable) && !is_prerelease(current)
    }

    /// Whether rho `current` may make way for an older one: a person
    /// switches back from a beta.
    pub(super) fn goes_back_from(self, current: &str) -> bool {
        self == Self::Switch(Releases::Stable) && is_prerelease(current)
    }
}

/// The config at `path`. Its warnings are left out: an update may run while
/// the TUI owns the terminal.
fn load(path: &Path) -> anyhow::Result<Config> {
    Ok(Config::load_with_warnings(path)?.0)
}

fn save(path: &Path, releases: Releases) -> anyhow::Result<()> {
    Config::edit(path, |config| {
        // Stable is the default, so it leaves no line in the file.
        config.releases = (releases == Releases::Beta).then_some(releases);
    })
}

/// The releases the config names. One that can't be read names none: then
/// an update takes Stable, which is never older than the rho that runs.
pub(super) fn saved() -> Releases {
    Config::default_path()
        .and_then(|path| load(&path))
        .ok()
        .and_then(|config| config.releases)
        .unwrap_or_default()
}

/// Ends the switch of a rho that was `current` to `releases`, saving the
/// beta, and says so in a line.
pub fn finish_switch(
    releases: Releases,
    switched: Switched,
    current: &str,
) -> anyhow::Result<&'static str> {
    finish_switch_in(&Config::default_path()?, releases, switched, current)
}

fn finish_switch_in(
    config: &Path,
    releases: Releases,
    switched: Switched,
    current: &str,
) -> anyhow::Result<&'static str> {
    if releases == Releases::Beta {
        save(config, releases).context(match switched {
            Switched::Installed => {
                "the beta is installed, but could not save that this machine follows it; switch to the beta again to get the next ones"
            }
            Switched::ByHand | Switched::NothingNewer => "could not save that this machine follows the beta",
        })?;
        if switched == Switched::NothingNewer && !is_prerelease(current) {
            return Ok("switched to the 4.0 beta; no newer beta is out yet, so you'll get the first one when it comes out");
        }
    }
    Ok(following(releases))
}

/// Says that `method` has no beta, and where to read how to get it.
pub fn only_stable(method: InstallMethod) -> String {
    format!(
        "installed with {}, which only has Stable, so it can't switch to the beta; see {SWITCHING_DOCS}",
        method.label()
    )
}

/// Says which releases this machine follows.
pub fn following(releases: Releases) -> &'static str {
    match releases {
        Releases::Stable => "following Stable releases",
        Releases::Beta => "following the 4.0 beta",
    }
}

/// Checks that the rho `method` installed is now `version`, as a switch
/// asked for. Only where betas are: the others stay on Stable, at versions
/// their packages set.
pub async fn check_switched(method: InstallMethod, version: &str) -> anyhow::Result<()> {
    if !method.has_beta() {
        return Ok(());
    }
    let installed = super::current_exe().context("could not find the rho executable")?;
    let printed = probe_version(&installed).await?;
    if printed != version {
        anyhow::bail!(
            "the installer finished, but {} reports rho {printed}, not {version}",
            installed.display()
        );
    }
    Ok(())
}

#[cfg(test)]
#[path = "update_releases_tests.rs"]
mod tests;
