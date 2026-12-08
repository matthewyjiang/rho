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

/// As if `lead` started every session on mac.
fn started(_: &SessionId, _: &SessionId) -> bool {
    true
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
// sender's notices, numbered from 1 again, are kept anew.
// Owner: mesh::received.
#[test]
fn a_notice_sent_again_is_kept_once_across_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let received = Received::load(dir.path());
    let first = received
        .take(&mac(), vec![notice(1), notice(2)], started)
        .unwrap();
    let again = received
        .take(&mac(), vec![notice(2), notice(3)], started)
        .unwrap();
    let restarted = Received::load(dir.path());
    let after_restart = restarted.take(&mac(), vec![notice(3)], started).unwrap();
    let delivered = first.1[0].id;
    restarted.delivered(delivered);
    let waiting: Vec<String> = Received::load(dir.path())
        .kept_for(&SessionId::new("lead"))
        .iter()
        .map(|kept| kept.about.to_string())
        .collect();
    restarted.forget(&mac().id);
    let relinked = restarted.take(&mac(), vec![notice(1)], started).unwrap();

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

// Covers: a notice is kept only for a session here that started or
// prompted the session it is of: one for any other session is taken, so
// the sender moves on, but kept for no one. A prompt kept here before it
// was sent lets its turn's notice in, across a restart, until the two
// machines are unlinked.
// Owner: mesh::received.
#[test]
fn a_notice_is_kept_only_for_a_session_that_asked_its_turn() {
    let dir = tempfile::tempdir().unwrap();
    let received = Received::load(dir.path());
    let nobody = |_: &SessionId, _: &SessionId| false;
    let unasked = received.take(&mac(), vec![notice(1)], nobody).unwrap();
    received
        .prompting(
            &SessionId::new("lead"),
            &SessionAddress::new(mac().id, SessionId::new("worker-2")),
        )
        .unwrap();
    let restarted = Received::load(dir.path());
    let prompted = restarted.take(&mac(), vec![notice(2)], nobody).unwrap();
    restarted.forget(&mac().id);
    let after_unlink = restarted.take(&mac(), vec![notice(2)], nobody).unwrap();

    assert_eq!(
        (about(&unasked), about(&prompted), about(&after_unlink)),
        ((1, vec![]), (2, vec!["worker-2".to_owned()]), (2, vec![]),)
    );
}
