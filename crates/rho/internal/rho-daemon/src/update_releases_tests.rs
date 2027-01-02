use pretty_assertions::assert_eq;
use rho_sessions::config::Releases;

use super::{finish_switch_in, load, save, Switched, Target};
use crate::update::{InstallMethod, UpdateInfo};

// Covers: an older rho is only ever installed when a person switches a beta
// back to Stable. Following either, as every automatic check does, goes to
// newer versions alone, 4.0.0 after its betas among them.
// Owner: update releases
#[test]
fn only_a_switch_back_from_a_beta_goes_to_an_older_rho() {
    use Releases::{Beta, Stable};
    let cases = [
        (Target::Follow(Stable), "4.0.0-beta.2", "3.46.0", false),
        (Target::Follow(Beta), "4.0.0-beta.2", "3.46.0", false),
        (Target::Follow(Beta), "4.0.0-beta.2", "4.0.0-beta.10", true),
        (Target::Follow(Beta), "4.0.0-beta.2", "4.0.0", true),
        (Target::Follow(Stable), "4.0.0-beta.2", "4.0.0", true),
        (Target::Switch(Beta), "3.46.0", "3.46.0", false),
        (Target::Switch(Beta), "3.46.0", "3.45.0", false),
        (Target::Switch(Beta), "3.46.0", "4.0.0-beta.1", true),
        (Target::Switch(Stable), "4.0.0-beta.2", "3.46.0", true),
        // A stable rho newer than the newest release is a build of main.
        (Target::Switch(Stable), "3.47.0", "3.46.0", false),
        (Target::Switch(Stable), "3.46.0", "3.46.0", false),
    ];
    for (target, current, latest, installs) in cases {
        let update = UpdateInfo {
            latest_tag: format!("rho-coding-agent-v{latest}"),
            latest_version: latest.to_owned(),
            current_version: current.to_owned(),
            target,
        };
        assert_eq!(
            update.is_available(),
            installs,
            "{target:?} from {current} with {latest} out"
        );
    }
}

// Covers: the choice of the beta ends with the stable release that follows it,
// and with nothing else: not with the next beta, nor for a stable rho that
// waits for the first one, nor against a person who just chose it.
// Owner: update releases
#[test]
fn only_an_update_from_a_beta_to_stable_ends_the_beta() {
    use Releases::{Beta, Stable};
    let cases = [
        (Target::Follow(Beta), "4.0.0-beta.2", "4.0.0", true),
        (Target::Follow(Beta), "4.0.0-beta.2", "4.0.0-beta.3", false),
        (Target::Follow(Beta), "3.46.0", "3.47.0", false),
        (Target::Switch(Beta), "4.0.0-beta.2", "4.0.0", false),
        (Target::Follow(Stable), "4.0.0-beta.2", "4.0.0", false),
    ];
    for (target, from, to, ends) in cases {
        assert_eq!(
            target.ends_beta(from, to),
            ends,
            "{target:?} from {from} to {to}"
        );
    }
}

// Covers: a config another program is saving never leaves a stable rho that
// follows the beta, whose next update would install one unasked: a switch
// back is saved before anything is installed, or stops there. A beta that is
// installed but not saved says so.
// Owner: update releases
#[test]
fn a_switch_that_cannot_be_saved_never_leaves_stable_following_the_beta() {
    use Releases::{Beta, Stable};
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join("config.toml");
    let start = |releases| Target::start_switch_in(&config, releases, InstallMethod::Script);
    let finish = |releases| finish_switch_in(&config, releases, Switched::Installed, "3.46.0");
    let followed = || load(&config).unwrap().releases;
    save(&config, Beta).unwrap();

    let busy = rho_sessions::edit_lock::acquire_edit_lock(&config).unwrap();
    assert!(start(Stable).is_err());
    assert_eq!(followed(), Some(Beta));
    drop(busy);

    start(Stable).unwrap();
    assert_eq!(followed(), None);

    start(Beta).unwrap();
    assert_eq!(followed(), None);
    let busy = rho_sessions::edit_lock::acquire_edit_lock(&config).unwrap();
    let error = finish(Beta).unwrap_err().to_string();
    assert!(error.starts_with("the beta is installed"), "{error}");
    // Ending a switch back writes nothing more.
    finish(Stable).unwrap();
    drop(busy);

    finish(Beta).unwrap();
    assert_eq!(followed(), Some(Beta));
}

// Covers: an update that can't look the newest release up goes on only where
// the latest stable one is no step back, never over a beta, even where the
// config doesn't say the machine follows it.
// Owner: update releases
#[test]
fn only_a_stable_rho_updates_without_knowing_the_release() {
    use Releases::{Beta, Stable};
    let cases = [
        (Target::Follow(Stable), "3.46.0", true),
        (Target::Follow(Stable), "4.0.0-beta.1", false),
        (Target::Follow(Beta), "3.46.0", false),
        (Target::Switch(Stable), "3.46.0", false),
    ];
    for (target, current, goes_on) in cases {
        assert_eq!(
            target.updates_blindly(current),
            goes_on,
            "{target:?} from {current}"
        );
    }
}
