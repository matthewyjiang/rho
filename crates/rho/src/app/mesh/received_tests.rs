use std::collections::HashSet;

use pretty_assertions::assert_eq;
use rho_protocol::{
    DaemonId, DaemonIdentity, MeshNotice, MeshNoticeEvent, SessionAddress, SessionId,
};

use super::Received;

fn mac() -> DaemonIdentity {
    DaemonIdentity::new(
        DaemonId::new("67e55044-10b1-426f-9247-bb680e5fe0c8").unwrap(),
        "mac",
    )
}

fn notice(seq: u64) -> MeshNotice {
    MeshNotice::new(
        seq,
        SessionId::new("lead"),
        SessionId::new(format!("worker-{seq}")),
        None,
        MeshNoticeEvent::Interrupted,
    )
}

/// Keeps that `lead` prompted each session on mac that the notices
/// numbered `seqs` are of.
fn lead_prompted(received: &Received, seqs: &[u64]) {
    for seq in seqs {
        let worker = SessionAddress::new(mac().id, notice(*seq).about);
        received
            .prompting(&SessionId::new("lead"), &worker)
            .unwrap();
    }
}

/// The sessions on mac that `taken`'s notices are of.
fn about(taken: &(u64, Vec<super::Kept>)) -> (u64, Vec<String>) {
    let (through, kept) = taken;
    (
        *through,
        kept.iter().map(|kept| kept.about.to_string()).collect(),
    )
}

// Covers: a machine's notices are kept once each, by number, across a
// restart here: one sent again, as after a dropped answer or the sender's
// restart, is answered as taken and kept no second time; a delivered
// notice is kept no more; and once the two machines are unlinked, the
// sender's notices are kept anew whatever their numbers, even from 1.
// Owner: mesh::received.
#[test]
fn a_notice_sent_again_is_kept_once_across_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let received = Received::load(dir.path());
    lead_prompted(&received, &[1, 2, 3]);
    let first = received.take(&mac(), vec![notice(1), notice(2)]).unwrap();
    let again = received.take(&mac(), vec![notice(2), notice(3)]).unwrap();
    let restarted = Received::load(dir.path());
    let after_restart = restarted.take(&mac(), vec![notice(3)]).unwrap();
    let delivered = first.1[0].id;
    restarted.delivered(delivered);
    let waiting: Vec<String> = Received::load(dir.path())
        .kept_for(&SessionId::new("lead"))
        .iter()
        .map(|kept| kept.about.to_string())
        .collect();
    restarted.forget(&mac().id);
    lead_prompted(&restarted, &[1]);
    let relinked = restarted.take(&mac(), vec![notice(1)]).unwrap();

    assert_eq!(
        (
            about(&first),
            about(&again),
            about(&after_restart),
            waiting,
            about(&relinked)
        ),
        (
            (2, vec!["worker-1".to_owned(), "worker-2".to_owned()]),
            (3, vec!["worker-3".to_owned()]),
            (3, vec![]),
            vec!["worker-2".to_owned(), "worker-3".to_owned()],
            (1, vec!["worker-1".to_owned()]),
        )
    );
}

// Covers: a notice is kept only for a session here that prompted the
// session it is of: one for any other session is taken, so
// the sender moves on, but kept for no one. A prompt kept here before it
// was sent lets its turn's notice in, across a restart, until the two
// machines are unlinked.
// Owner: mesh::received.
#[test]
fn a_notice_is_kept_only_for_a_session_that_asked_its_turn() {
    let dir = tempfile::tempdir().unwrap();
    let received = Received::load(dir.path());
    let unasked = received.take(&mac(), vec![notice(1)]).unwrap();
    lead_prompted(&received, &[2]);
    let restarted = Received::load(dir.path());
    let prompted = restarted.take(&mac(), vec![notice(2)]).unwrap();
    restarted.forget(&mac().id);
    let after_unlink = restarted.take(&mac(), vec![notice(2)]).unwrap();

    assert_eq!(
        (about(&unasked), about(&prompted), about(&after_unlink)),
        ((1, vec![]), (2, vec!["worker-2".to_owned()]), (2, vec![]),)
    );
}

// Covers: reading the links forgets a machine no longer linked, as an
// unlink this daemon never got to forget, so its notices are kept anew,
// whatever their numbers, once the two link again; a linked machine's
// numbers stay.
// Owner: mesh::received.
#[test]
fn a_machine_no_longer_linked_is_forgotten_as_the_links_are_read() {
    let dir = tempfile::tempdir().unwrap();
    let received = Received::load(dir.path());
    lead_prompted(&received, &[1]);
    received.take(&mac(), vec![notice(1)]).unwrap();
    received.keep_only(&HashSet::from([mac().id]));
    let still_linked = received.take(&mac(), vec![notice(1)]).unwrap();
    received.keep_only(&HashSet::new());
    let relinked = Received::load(dir.path());
    lead_prompted(&relinked, &[1]);
    let after_relink = relinked.take(&mac(), vec![notice(1)]).unwrap();

    assert_eq!(
        (about(&still_linked), about(&after_relink)),
        ((1, vec![]), (1, vec!["worker-1".to_owned()]))
    );
}
