use pretty_assertions::assert_eq;
use rho_protocol::{ProtocolVersion, PROTOCOL_VERSION};

use super::older_of;

// Covers: of two machines being linked whose rhos speak different
// protocols, the one with the older rho is named, whichever redeems the
// code: one that names no protocol is from before 4.0, so older. Two that
// speak the same one link.
// Owner: mesh::link.
#[test]
fn the_machine_with_the_older_rho_is_named() {
    let ProtocolVersion { major, minor } = PROTOCOL_VERSION;
    let cases = [
        (Some(PROTOCOL_VERSION), None),
        (None, Some("mac")),
        (Some(ProtocolVersion::new(0, 1)), Some("mac")),
        (Some(ProtocolVersion::new(major, minor + 1)), Some("here")),
        (Some(ProtocolVersion::new(major + 1, 0)), Some("here")),
    ];
    for (protocol, older) in cases {
        assert_eq!(older_of("here", "mac", protocol), older, "{protocol:?}");
    }
}
