use pretty_assertions::assert_eq;
use rho_protocol::PermissionMode as Wire;

use super::{within_cap, Unoffered};
use crate::caller_context::ModeCap;
use rho_other_agents::permission::PermissionMode;

/// A case's name, the mode the session opened in, the modes it offers, the
/// cap, and the mode it is put in, or the refusal.
type Case = (
    &'static str,
    Wire,
    &'static [Wire],
    PermissionMode,
    Result<Option<Wire>, Unoffered>,
);

// Covers: the mode a session opened under a grant's mode cap, as a linked
// machine's and the sessions its line starts are, is put in so it runs
// within the cap: left as it opened when within, else the most permissive
// mode it offers within the cap, and refused when it offers none or runs
// in a mode this rho cannot rank.
// Owner: daemon_host::sessions::mode_cap.
#[test]
fn a_capped_session_is_put_in_the_most_permissive_mode_within_its_cap() {
    const ALL: &[Wire] = &[
        Wire::Plan,
        Wire::Supervised,
        Wire::AllowEdits,
        Wire::Auto,
        Wire::Bypass,
    ];
    let cases: [Case; 5] = [
        (
            "within the cap",
            Wire::AllowEdits,
            ALL,
            PermissionMode::Auto,
            Ok(None),
        ),
        (
            "above the cap, lowered to the cap",
            Wire::Bypass,
            ALL,
            PermissionMode::AllowEdits,
            Ok(Some(Wire::AllowEdits)),
        ),
        (
            "above the cap, lowered to the most permissive mode offered under it",
            Wire::Bypass,
            &[Wire::Plan, Wire::Supervised, Wire::Bypass],
            PermissionMode::Auto,
            Ok(Some(Wire::Supervised)),
        ),
        (
            "above the cap, offering nothing under it",
            Wire::Bypass,
            &[Wire::Auto, Wire::Bypass],
            PermissionMode::Plan,
            Err(Unoffered),
        ),
        (
            "a mode this rho cannot rank counts as above any cap",
            Wire::Unknown,
            ALL,
            PermissionMode::Bypass,
            Ok(Some(Wire::Bypass)),
        ),
    ];
    for (name, current, available, cap, expected) in cases {
        let got = within_cap(current, available, ModeCap(cap));
        assert_eq!(got, expected, "{name}");
    }
}
