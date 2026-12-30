//! Whether this machine accepts devices the machines linked with it vouch
//! for (`docs/mesh.md`, "Vouching for a device"): the setting, kept in
//! `<state dir>/vouches.json`, and the rule a vouch is held to.
//!
//! The setting is on until a person turns it off
//! (`rho/mesh/accept_vouched`). It lives in a file of its own, which no
//! earlier rho rewrites, so turning it off sticks. A file that cannot be
//! read reads as off: a vouch is refused rather than let through. The same
//! setting and rule hold a link code minted for a machine a linked machine
//! vouches for (`rho/mesh/link/mint`).

use std::path::Path;

use rho_protocol::{LinkGrant, VouchRefusal};
use serde::{Deserialize, Serialize};

use rho_atomic_file::state_file;

/// The file's name in the daemon's state directory.
const FILE: &str = "vouches.json";

/// What the file holds.
#[derive(Debug, Serialize, Deserialize)]
struct Stored {
    accept: bool,
}

impl Default for Stored {
    fn default() -> Self {
        Self { accept: true }
    }
}

/// Whether the daemon whose state is in `state_dir` accepts vouched
/// devices: on unless a person turned it off, and off when the setting
/// cannot be read, said in the log. Blocking.
pub(crate) fn accepted(state_dir: &Path) -> bool {
    match stored(state_dir) {
        Ok(accept) => accept,
        Err(error) => {
            tracing::warn!(
                error = %format!("{error:#}"),
                "could not read whether this machine accepts vouched devices; refusing them until it can"
            );
            false
        }
    }
}

/// The setting of the daemon whose state is in `state_dir`, as stored: on
/// unless a person turned it off. Blocking.
pub(crate) fn stored(state_dir: &Path) -> anyhow::Result<bool> {
    state_file::read::<Stored>(&state_dir.join(FILE), "the vouch setting")
        .map(|stored| stored.accept)
}

/// Sets whether the daemon whose state is in `state_dir` accepts vouched
/// devices. Blocking.
pub(crate) fn set_accepted(state_dir: &Path, accept: bool) -> anyhow::Result<()> {
    state_file::write(&state_dir.join(FILE), &Stored { accept })
}

/// Whether a machine whose setting is `accepted`, and which lets the
/// vouching machine do `grant`, takes its vouch: only while the setting is
/// on and the grant is all a new link may do. A device's token controls
/// the machine fully, so a vouch must not reach past a grant a person
/// lowered.
pub(crate) fn admits(accepted: bool, grant: &LinkGrant) -> Result<(), VouchRefusal> {
    if !accepted {
        return Err(VouchRefusal::NotAccepted);
    }
    full_grant(grant)
}

/// Whether `grant` is all a new link may do, as a vouch to or for the
/// machine it is given needs: one a person lowered refuses as
/// [`VouchRefusal::GrantLowered`].
pub(crate) fn full_grant(grant: &LinkGrant) -> Result<(), VouchRefusal> {
    if *grant != LinkGrant::default() {
        return Err(VouchRefusal::GrantLowered);
    }
    Ok(())
}

#[cfg(test)]
#[path = "vouch_tests.rs"]
mod tests;
