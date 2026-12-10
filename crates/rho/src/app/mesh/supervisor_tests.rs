use std::time::Duration;

use pretty_assertions::assert_eq;
use rho_protocol::{AwayReason, DaemonId};

use super::{
    super::dial_budget::{DialStop, Stalled},
    replaces, DialFailed, Down, LinkUnavailable, Peers,
};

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

// Covers: a failed dial keeps when a machine went quiet, said it was going
// away, or first refused this machine, so a machine that said it is asleep
// stays asleep while it can't be reached, a bridge that went silent counts
// as one that can't be reached, and only a refused token or a rho that
// can't keep a link says something new.
// Owner: mesh::supervisor.
#[test]
fn a_failed_dial_keeps_what_was_known_of_the_machine() {
    const THEN: u64 = 1_000;
    const NOW: u64 = 2_000;
    let asleep = Down::Asleep {
        since: THEN,
        reason: AwayReason::Sleep,
    };
    let unreachable = || DialFailed::Unreachable("refused".to_owned());
    let stalled = || DialFailed::Stalled {
        at: "its bridge".to_owned(),
        stalled: Stalled {
            stop: DialStop::FirstAnswer,
            limit: Duration::from_secs(30),
            waited: Duration::from_secs(30),
        },
    };
    let cases = [
        (
            Down::Connecting,
            unreachable(),
            Down::Unreachable { since: NOW },
        ),
        (asleep.clone(), unreachable(), asleep.clone()),
        (
            Down::Connecting,
            stalled(),
            Down::Unreachable { since: NOW },
        ),
        (asleep.clone(), stalled(), asleep.clone()),
        (
            Down::Unreachable { since: THEN },
            unreachable(),
            Down::Unreachable { since: THEN },
        ),
        (
            Down::Unlinked { since: THEN },
            unreachable(),
            Down::Unreachable { since: NOW },
        ),
        (
            asleep.clone(),
            DialFailed::Refused,
            Down::Unlinked { since: NOW },
        ),
        (
            Down::Unlinked { since: THEN },
            DialFailed::Refused,
            Down::Unlinked { since: THEN },
        ),
        (
            asleep,
            DialFailed::Outdated { version: None },
            Down::NeedsUpdate {
                version: "from before rho kept links up".to_owned(),
            },
        ),
    ];
    for (was, failed, expected) in cases {
        assert_eq!(was.after(&failed, NOW), expected, "{was:?} then {failed}");
    }
}

// Covers: before the supervisor first read the links, a machine it keeps
// no link of may yet be linked (`NotReadYet`, which passes); once it read
// them, it is linked no more.
// Owner: mesh::supervisor (`Links::lookup`).
#[test]
fn a_machine_not_found_before_the_first_read_may_yet_be_linked() {
    let unread = Peers::default();
    let read = Peers {
        loaded: 1,
        ..Peers::default()
    };

    assert_eq!(
        (unread.lookup("b"), read.lookup("b")),
        (Err(LinkUnavailable::NotReadYet), Ok(None))
    );
}
