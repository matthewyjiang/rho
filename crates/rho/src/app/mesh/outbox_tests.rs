use std::collections::HashSet;

use pretty_assertions::assert_eq;
use rho_protocol::{DaemonId, MeshNoticeEvent, SessionId};

use super::{Outbox, Owed};

fn mac() -> DaemonId {
    DaemonId::new("67e55044-10b1-426f-9247-bb680e5fe0c8").unwrap()
}

fn lab() -> DaemonId {
    DaemonId::new("1b4e28ba-2fa1-11d2-883f-0016d3cca427").unwrap()
}

fn owed(key: &str) -> Owed {
    Owed {
        key: key.to_owned(),
        to: SessionId::new("lead"),
        about: SessionId::new(key),
        name: None,
        event: MeshNoticeEvent::Cancelled,
    }
}

/// What `outbox` would send `machine`, in order: each notice's number and
/// key.
fn pending(outbox: &Outbox, machine: &DaemonId) -> Vec<(u64, String)> {
    let state = outbox.state();
    state.boxes.get(machine).map_or_else(Vec::new, |peer| {
        peer.pending
            .iter()
            .map(|entry| (entry.notice.seq, entry.key.clone()))
            .collect()
    })
}

// Covers: notices owed to a machine are numbered in the order they are
// handed over and kept across a restart; one handed over again by what it
// is of, as a restart between keeping it and its job letting go does, is
// kept once, and every hand-over lets go of what kept it before.
// Owner: mesh::outbox.
#[test]
fn a_notice_handed_over_again_is_kept_once_in_order_across_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let outbox = Outbox::load(dir.path());
    let mut handed = 0;
    for key in ["first", "second", "first"] {
        assert!(outbox.append(&mac(), owed(key), || handed += 1));
    }
    let restarted = Outbox::load(dir.path());
    assert!(restarted.append(&mac(), owed("second"), || handed += 1));
    assert!(restarted.append(&mac(), owed("third"), || handed += 1));

    assert_eq!(
        (pending(&restarted, &mac()), handed),
        (
            vec![
                (1, "first".to_owned()),
                (2, "second".to_owned()),
                (3, "third".to_owned())
            ],
            5
        )
    );
}

// Covers: once the links are read, the notices of a machine no longer
// linked are dropped, and one handed over for it later is dropped as it
// comes, still letting go of what kept it, so it is never sent to a
// machine linked again later; a linked machine's stay.
// Owner: mesh::outbox.
#[test]
fn notices_for_a_machine_no_longer_linked_are_dropped() {
    let dir = tempfile::tempdir().unwrap();
    let outbox = Outbox::load(dir.path());
    outbox.append(&mac(), owed("mac's"), || {});
    outbox.append(&lab(), owed("lab's"), || {});
    outbox.keep_only(HashSet::from([lab()]));
    let mut handed = false;
    let kept = outbox.append(&mac(), owed("late"), || handed = true);
    let restarted = Outbox::load(dir.path());

    assert_eq!(
        (
            pending(&restarted, &mac()),
            pending(&restarted, &lab()),
            kept,
            handed
        ),
        (vec![], vec![(1, "lab's".to_owned())], false, true)
    );
}
