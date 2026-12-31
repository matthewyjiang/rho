use pretty_assertions::assert_eq;
use rho_protocol::{LinkGrant, PermissionMode, VouchRefusal};

use super::{accepted, admits, set_accepted, FILE};

// Covers: a machine takes a vouch only while its setting is on and it lets
// the vouching machine do all a new link may; any lowered part, sessions
// off, a lower mode or limited folders, refuses it as lowered, and the
// setting off refuses it whatever the grant.
// Owner: mesh::vouch.
#[test]
fn a_vouch_is_taken_only_with_the_setting_on_and_the_full_default_grant() {
    let lowered = [
        LinkGrant::default().without_sessions(),
        LinkGrant::default().up_to(PermissionMode::Auto),
        LinkGrant::default().in_folders(vec!["/srv".into()]),
    ];
    let mut cases = vec![
        admits(/*accepted*/ true, &LinkGrant::default()),
        admits(/*accepted*/ false, &LinkGrant::default()),
    ];
    cases.extend(lowered.iter().map(|grant| admits(/*accepted*/ true, grant)));
    assert_eq!(
        cases,
        [
            Ok(()),
            Err(VouchRefusal::NotAccepted),
            Err(VouchRefusal::GrantLowered),
            Err(VouchRefusal::GrantLowered),
            Err(VouchRefusal::GrantLowered),
        ]
    );
}

// Covers: the setting is on until a person turns it off, which sticks
// across reads, and a setting the daemon cannot read refuses vouches
// rather than letting them through.
// Owner: mesh::vouch.
#[test]
fn the_setting_is_on_until_turned_off_and_off_when_unreadable() {
    let state = tempfile::tempdir().unwrap();
    let fresh = accepted(state.path());
    set_accepted(state.path(), false).unwrap();
    let off = accepted(state.path());
    set_accepted(state.path(), true).unwrap();
    let on = accepted(state.path());
    std::fs::write(state.path().join(FILE), "not json").unwrap();
    let unreadable = accepted(state.path());
    assert_eq!([fresh, off, on, unreadable], [true, false, true, false]);
}
