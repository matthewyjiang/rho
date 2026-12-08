use pretty_assertions::assert_eq;
use rho_protocol::DaemonId;

use super::replaces;

const LOWER: &str = "1b4e28ba-2fa1-11d2-883f-0016d3cca427";
const HIGHER: &str = "67e55044-10b1-426f-9247-bb680e5fe0c8";

/// The dialer of the connection kept once connections opened by `dialers`
/// came up in that order.
fn kept<'a>(dialers: &[&'a DaemonId]) -> &'a DaemonId {
    let (first, rest) = dialers.split_first().unwrap();
    rest.iter().fold(
        *first,
        |kept, new| if replaces(new, kept) { new } else { kept },
    )
}

// Covers: when two linked machines dial each other at once, each side keeps
// the connection the lower daemon id opened, whichever came up first, so
// the two keep the same one; a daemon that dials again, having taken its
// connection for dead, replaces it.
// Owner: mesh::supervisor.
#[test]
fn both_sides_keep_the_connection_the_lower_id_opened() {
    let lower = DaemonId::new(LOWER).unwrap();
    let higher = DaemonId::new(HIGHER).unwrap();
    // The dialers in the order their connections came up: whose is kept,
    // and whether the last replaced the one kept before it.
    let cases: [(&[&DaemonId], (&DaemonId, bool)); 4] = [
        (&[&lower, &higher], (&lower, false)),
        (&[&higher, &lower], (&lower, true)),
        (&[&higher, &higher], (&higher, true)),
        (&[&lower, &higher, &lower], (&lower, true)),
    ];
    for (dialers, (expected, newest)) in cases {
        let last = dialers.last().unwrap();
        assert_eq!(
            (
                kept(dialers),
                replaces(last, kept(&dialers[..dialers.len() - 1]))
            ),
            (expected, newest),
            "{dialers:?}"
        );
    }
}
