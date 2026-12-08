use pretty_assertions::assert_eq;
use rho_protocol::{ErrorCode, PermissionMode as Wire};

use super::within_cap;
use crate::{
    app::daemon_host::sessions::SessionLimit, caller_context::Workspaces,
    permission::PermissionMode,
};

/// A case's name, the mode the session opened in, the modes it offers, the
/// cap, and the mode it is put in, or the refusal.
type Case = (
    &'static str,
    Wire,
    &'static [Wire],
    PermissionMode,
    Result<Option<Wire>, ErrorCode>,
);

// Covers: the mode a linked machine's new session is put in so it runs
// within its grant's cap: left as it opened when within, else the most
// permissive mode it offers within the cap, and refused when it offers
// none or runs in a mode this rho cannot rank.
// Owner: daemon_host::mesh::linked.
#[test]
fn a_linked_machines_session_is_put_in_the_most_permissive_mode_within_its_cap() {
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
            Err(ErrorCode::NotForLinkedMachines),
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
        let limit = SessionLimit {
            machine: "mac".to_owned(),
            call: rho_protocol::methods::SESSION_NEW,
            max_mode: cap,
            workspaces: Workspaces::Any,
        };
        let got = within_cap(current, available, &limit).map_err(|error| error.error_code());
        assert_eq!(got, expected.map_err(Some), "{name}");
    }
}
