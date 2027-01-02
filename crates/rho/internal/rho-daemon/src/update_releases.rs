//! Which releases an update takes: the ones this machine follows, its
//! `behavior.releases`, or the ones a person switches it to. Only a switch
//! back from a beta to Stable ever installs an older rho, and a switch is
//! saved once it is done.

use anyhow::Context;
use rho_daemon_link::{daemon::probe_version, version::is_prerelease};
use rho_sessions::config::{Config, Releases};

use super::InstallMethod;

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

    /// A switch to `releases`. Fails where `method` does not have them, or
    /// the config that keeps the choice can't be read, before anything is
    /// installed.
    pub fn switch(releases: Releases, method: InstallMethod) -> anyhow::Result<Self> {
        if releases == Releases::Beta && !method.has_beta() {
            anyhow::bail!(
                "installed with {}, which only has Stable, so nothing was changed; see {SWITCHING_DOCS}",
                method.label()
            );
        }
        load()?;
        Ok(Self::Switch(releases))
    }

    pub fn releases(self) -> Releases {
        match self {
            Self::Follow(releases) | Self::Switch(releases) => releases,
        }
    }

    /// Whether rho `current` may make way for an older one: a person
    /// switches back from a beta.
    pub(super) fn goes_back_from(self, current: &str) -> bool {
        self == Self::Switch(Releases::Stable) && is_prerelease(current)
    }
}

/// This machine's config. Its warnings are left out: an update may run while
/// the TUI owns the terminal.
fn load() -> anyhow::Result<Config> {
    Ok(Config::load_with_warnings(&Config::default_path()?)?.0)
}

/// The releases the config names. One that can't be read names none: then
/// an update takes Stable, which is never older than the rho that runs.
pub(super) fn saved() -> Releases {
    load()
        .ok()
        .and_then(|config| config.releases)
        .unwrap_or_default()
}

/// Ends the switch of a rho that was `current` to `releases`: saves it, and
/// says so in a line.
pub fn save_switch(
    releases: Releases,
    switched: Switched,
    current: &str,
) -> anyhow::Result<&'static str> {
    let before = Config::edit(&Config::default_path()?, |config| {
        // Stable is the default, so it leaves no line in the file.
        let chosen = (releases == Releases::Beta).then_some(releases);
        std::mem::replace(&mut config.releases, chosen)
    })
    .context("could not save which releases this machine follows")?;
    Ok(match (releases, switched) {
        (Releases::Beta, Switched::NothingNewer) if !is_prerelease(current) => {
            "switched to the 4.0 beta; no newer beta is out yet, so you'll get the first one when it comes out"
        }
        (Releases::Stable, Switched::NothingNewer) if before != Some(Releases::Beta) => {
            "already on Stable"
        }
        (releases, _) => following(releases),
    })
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
