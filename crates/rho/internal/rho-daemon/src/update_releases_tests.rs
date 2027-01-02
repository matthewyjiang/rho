use pretty_assertions::assert_eq;
use rho_sessions::config::Releases;

use super::Target;
use crate::update::UpdateInfo;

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
