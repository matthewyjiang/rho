use std::collections::{BTreeSet, HashMap, HashSet};

use pretty_assertions::assert_eq;
use rho_protocol::{
    DaemonFeature, DaemonId, DaemonIdentity, DeviceClientId, MeshNoticeEvent, SessionAddress,
    SessionId,
};

use super::{CommandStall, Outbox, Owed, OwedCommand, PeerCommand};
use crate::app::mesh::{received::Received, store::LinkId};

/// When the links are read, in Unix seconds, in these tests.
const NOW: u64 = 1_000;

fn mac() -> DaemonId {
    DaemonId::new("67e55044-10b1-426f-9247-bb680e5fe0c8").unwrap()
}

fn lab() -> DaemonId {
    DaemonId::new("1b4e28ba-2fa1-11d2-883f-0016d3cca427").unwrap()
}

fn mac_named() -> DaemonIdentity {
    DaemonIdentity::new(mac(), "mac")
}

fn lab_named() -> DaemonIdentity {
    DaemonIdentity::new(lab(), "lab")
}

fn revoke(client_id: &str, revoked_at: u64) -> PeerCommand {
    PeerCommand::RevokeDevice {
        client_id: DeviceClientId::new(client_id).unwrap(),
        device: None,
        revoked_at,
    }
}

/// Each command `outbox` keeps, by machine.
fn commands(outbox: &Outbox) -> Vec<(DaemonId, PeerCommand)> {
    outbox
        .commands()
        .into_iter()
        .map(|(machine, owed)| (machine, owed.command))
        .collect()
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
    outbox.keep_only(HashSet::from([lab()]), NOW);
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

// Covers: a command owed to linked machines, as removing a machine from
// every machine owes, is kept once for each across a restart, beside the
// notices, whose numbers it does not take, and dropped with the notices of
// a machine no longer linked.
// Owner: mesh::outbox.
#[test]
fn a_command_is_kept_once_per_machine_until_it_is_unlinked() {
    let dir = tempfile::tempdir().unwrap();
    let outbox = Outbox::load(dir.path());
    let nas = DaemonIdentity::new(
        DaemonId::new("0b4e7a1c-2d3f-4a5b-8c6d-7e8f9a0b1c2d").unwrap(),
        "nas",
    );
    let unlink_nas = PeerCommand::UnlinkPeer {
        machine: nas,
        removed_at: 100,
        link: LinkId::new("1a2b3c4d5e6f7a8b"),
    };
    outbox
        .command(&[mac_named(), lab_named()], &unlink_nas)
        .unwrap();
    outbox.append(&mac(), owed("notice"), || {});
    let restarted = Outbox::load(dir.path());
    restarted.command(&[mac_named()], &unlink_nas).unwrap();
    let kept = commands(&restarted);
    restarted.keep_only(HashSet::from([lab()]), NOW);

    assert_eq!(
        (
            kept,
            pending(&restarted, &mac()),
            commands(&Outbox::load(dir.path()))
        ),
        (
            vec![(lab(), unlink_nas.clone()), (mac(), unlink_nas.clone())],
            vec![],
            vec![(lab(), unlink_nas)],
        )
    );
}

// Covers: removing a machine again keeps one command for it, the later;
// a removal this machine took back by linking the machine again, so it
// keeps another link with it than the one removed, is dropped, while one
// whose removed link it still keeps, as when the unlink here failed,
// stays.
// Owner: mesh::outbox.
#[test]
fn a_removal_is_taken_back_by_linking_again() {
    let dir = tempfile::tempdir().unwrap();
    let outbox = Outbox::load(dir.path());
    let removal = |id: &str, link: &str| PeerCommand::UnlinkPeer {
        machine: DaemonIdentity::new(DaemonId::new(id).unwrap(), "removed"),
        removed_at: 100,
        link: LinkId::new(link),
    };
    let (relinked, kept) = (
        "0b4e7a1c-2d3f-4a5b-8c6d-7e8f9a0b1c2d",
        "9f8e7d6c-5b4a-4392-8170-6f5e4d3c2b1a",
    );
    outbox
        .command(&[mac_named()], &removal(relinked, "first"))
        .unwrap();
    outbox
        .command(&[mac_named()], &removal(relinked, "second"))
        .unwrap();
    outbox
        .command(&[mac_named()], &removal(kept, "only"))
        .unwrap();
    let removed_twice = commands(&outbox);
    outbox.drop_taken_back(&HashMap::from([
        (DaemonId::new(relinked).unwrap(), LinkId::new("third")),
        (DaemonId::new(kept).unwrap(), LinkId::new("only")),
    ]));

    assert_eq!(
        (removed_twice, commands(&Outbox::load(dir.path()))),
        (
            vec![
                (mac(), removal(relinked, "second")),
                (mac(), removal(kept, "only"))
            ],
            vec![(mac(), removal(kept, "only"))],
        )
    );
}

// Covers: a command a later rho kept, which this rho does not know, stays
// in the file as it was when this rho saves it, beside one it keeps, and
// is neither listed nor sent.
// Owner: mesh::outbox.
#[test]
fn a_command_a_later_rho_kept_stays_as_it_was() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(super::FILE);
    let later = serde_json::json!({"kind": "a_later_command", "machine": "nas"});
    let file =
        serde_json::json!({ lab().to_string(): {"next": 1, "pending": [], "commands": [later]} });
    std::fs::write(&path, file.to_string()).unwrap();
    let outbox = Outbox::load(dir.path());
    let nas = DaemonIdentity::new(
        DaemonId::new("0b4e7a1c-2d3f-4a5b-8c6d-7e8f9a0b1c2d").unwrap(),
        "nas",
    );
    let unlink_nas = PeerCommand::UnlinkPeer {
        machine: nas,
        removed_at: 100,
        link: LinkId::new("1a2b3c4d5e6f7a8b"),
    };
    outbox.command(&[lab_named()], &unlink_nas).unwrap();
    let every_feature = BTreeSet::from([DaemonFeature::JoinOnce]);
    let saved: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();

    assert_eq!(
        (
            commands(&outbox),
            outbox.next_command(&lab(), 0, &every_feature),
            saved[lab().to_string()]["commands"].clone(),
        ),
        (
            vec![(lab(), unlink_nas.clone())],
            Some(unlink_nas.clone()),
            serde_json::json!([
                later,
                serde_json::json!({
                    "kind": "unlink_peer",
                    "machine": {"id": "0b4e7a1c-2d3f-4a5b-8c6d-7e8f9a0b1c2d", "name": "nas"},
                    "removed_at": 100,
                    "link": "1a2b3c4d5e6f7a8b",
                    "owed_to": "lab",
                })
            ]),
        )
    );
}

// Covers: a machine that took later numbers than this one owes it, as
// after this file was lost, has the notices still owed numbered past
// them; a notice handed over while that happens is still sent once its
// turn comes, and numbers past the highest are refused rather than wrap.
// Owner: mesh::outbox.
#[test]
fn notices_numbered_past_what_a_machine_took_still_go() {
    let dir = tempfile::tempdir().unwrap();
    let outbox = Outbox::load(dir.path());
    outbox.append(&mac(), owed("first"), || {});
    outbox.append(&mac(), owed("second"), || {
        assert!(outbox.renumber(&mac(), 5));
    });
    let numbered = pending(&outbox, &mac());
    outbox.kept(&mac(), 6);
    let next = outbox.next(&mac()).map(|notice| notice.seq);

    assert_eq!(
        (
            numbered,
            next,
            outbox.renumber(&mac(), u64::MAX),
            outbox.renumber(&mac(), u64::MAX - 2)
        ),
        (
            vec![(6, "first".to_owned()), (7, "second".to_owned())],
            Some(7),
            false,
            false
        )
    );
}

// Covers: a machine that took numbers just short of the highest leaves
// room for as many notices as there are numbers; the next one is not
// kept, so what kept it still does, rather than numbered past the highest.
// Owner: mesh::outbox.
#[test]
fn notices_are_never_numbered_past_the_highest_number() {
    let dir = tempfile::tempdir().unwrap();
    let outbox = Outbox::load(dir.path());
    outbox.append(&mac(), owed("first"), || {});
    let renumbered = outbox.renumber(&mac(), u64::MAX - 3);
    let last = outbox.append(&mac(), owed("last"), || {});
    let mut handed = false;
    let past = outbox.append(&mac(), owed("past"), || handed = true);

    assert_eq!(
        (renumbered, last, past, handed, pending(&outbox, &mac())),
        (
            true,
            true,
            false,
            false,
            vec![
                (u64::MAX - 2, "first".to_owned()),
                (u64::MAX - 1, "last".to_owned())
            ]
        )
    );
}

// Covers: unlinking a machine that used up the numbers, as by answering
// past them, starts its numbers over, across a restart, so it can be
// linked again and told anew, keeping a command kept once it is unlinked.
// Owner: mesh::outbox.
#[test]
fn a_machine_whose_numbers_ran_out_is_numbered_from_1_once_linked_again() {
    let dir = tempfile::tempdir().unwrap();
    let outbox = Outbox::load(dir.path());
    outbox.keep_only(HashSet::from([mac()]), NOW);
    outbox.append(&mac(), owed("first"), || {});
    outbox.renumber(&mac(), u64::MAX - 3);
    outbox.append(&mac(), owed("last"), || {});
    let used_up = !outbox.append(&mac(), owed("past"), || {});
    outbox
        .command(&[mac_named()], &revoke("phone", 100))
        .unwrap();
    outbox.keep_only(HashSet::new(), NOW);
    let relinked = Outbox::load(dir.path());
    relinked.keep_only(HashSet::from([mac()]), NOW);
    relinked.append(&mac(), owed("relinked"), || {});

    assert_eq!(
        (used_up, pending(&relinked, &mac()), commands(&relinked)),
        (
            true,
            vec![(1, "relinked".to_owned())],
            vec![(mac(), revoke("phone", 100))]
        )
    );
}

// Covers: a machine that missed an unlink, keeping the last number it
// took, is linked again: the notices owed it go on numbered past that
// one, so it keeps the next rather than taking it for one it took.
// Owner: mesh::outbox (with mesh::received, the far side).
#[test]
fn a_machine_that_missed_an_unlink_still_takes_the_next_notice() {
    let (sender, far) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let outbox = Outbox::load(sender.path());
    let received = Received::load(far.path());
    let this = DaemonIdentity::new(mac(), "mac");
    for about in ["before", "after"] {
        let asked = SessionAddress::new(mac(), SessionId::new(about));
        received.prompting(&SessionId::new("lead"), &asked).unwrap();
    }
    let send = |outbox: &Outbox| {
        let notice = outbox.next(&mac()).expect("a notice waits");
        let seq = notice.seq;
        let (through, kept) = received.take(&this, vec![notice]).unwrap();
        outbox.kept(&mac(), through);
        let about: Vec<String> = kept.iter().map(|kept| kept.about.to_string()).collect();
        (seq, through, about)
    };
    outbox.keep_only(HashSet::from([mac()]), NOW);
    outbox.append(&mac(), owed("before"), || {});
    let before = send(&outbox);
    outbox.keep_only(HashSet::new(), NOW);
    let relinked = Outbox::load(sender.path());
    relinked.keep_only(HashSet::from([mac()]), NOW);
    relinked.append(&mac(), owed("after"), || {});
    let after = send(&relinked);

    assert_eq!(
        (before, after),
        (
            (1, 1, vec!["before".to_owned()]),
            (2, 2, vec!["after".to_owned()])
        )
    );
}

// Covers: a revoke owed to linked machines is kept once for each, revoking
// again replacing it, across a restart; it goes only to a machine whose
// rho takes it, and is owed no more once answered. One owed to a machine
// found unlinked before it answered, as the links are read, is never sent,
// but stays, marked unlinked then, under the name it was owed to, until a
// person dismisses it; one still owed is not dismissed.
// Owner: mesh::outbox.
#[test]
fn a_revoke_waits_until_answered_or_dismissed_once_unlinked() {
    let dir = tempfile::tempdir().unwrap();
    let outbox = Outbox::load(dir.path());
    let gone = DaemonIdentity::new(
        DaemonId::new("0b4e7a1c-2d3f-4a5b-8c6d-7e8f9a0b1c2d").unwrap(),
        "gone",
    );
    outbox.keep_only(HashSet::from([mac(), lab()]), NOW);
    let machines = [mac_named(), lab_named()];
    outbox.command(&machines, &revoke("phone", 100)).unwrap();
    outbox.command(&machines, &revoke("phone", 101)).unwrap();
    outbox.keep_only(HashSet::from([lab()]), NOW + 1);
    let restarted = Outbox::load(dir.path());
    restarted
        .command(std::slice::from_ref(&gone), &revoke("tablet", 102))
        .unwrap();
    restarted.keep_only(HashSet::from([lab()]), NOW + 2);
    let owed_before = restarted.commands();

    let joins = BTreeSet::from([DaemonFeature::JoinOnce]);
    let to_an_old_rho = restarted.next_command(&lab(), 0, &BTreeSet::new());
    let to_the_unlinked = restarted.next_command(&mac(), 0, &joins);
    let sent = restarted.next_command(&lab(), 0, &joins);
    let phone = |command: &PeerCommand| *command == revoke("phone", 101);
    let still_owed_dismissed = restarted.dismiss(&lab(), phone).unwrap();
    restarted.command_done(&lab(), 0, &revoke("phone", 101));
    let dismissed = restarted.dismiss(&mac(), phone).unwrap();
    let owed = |command: PeerCommand, owed_to: &str, unlinked: Option<u64>| OwedCommand {
        command,
        owed_to: owed_to.to_owned(),
        unlinked,
    };

    assert_eq!(
        (
            owed_before,
            to_an_old_rho,
            to_the_unlinked,
            sent,
            still_owed_dismissed,
            dismissed,
            Outbox::load(dir.path()).commands(),
        ),
        (
            vec![
                (
                    gone.id.clone(),
                    owed(revoke("tablet", 102), "gone", Some(NOW + 2))
                ),
                (lab(), owed(revoke("phone", 101), "lab", None)),
                (mac(), owed(revoke("phone", 101), "mac", Some(NOW + 1))),
            ],
            None,
            None,
            Some(revoke("phone", 101)),
            false,
            true,
            vec![(gone.id, owed(revoke("tablet", 102), "gone", Some(NOW + 2)))],
        )
    );
}

// Covers: a command a machine refuses is sent again only after every
// other owed it, the one refused longest ago first, so a revoke it keeps
// refusing holds up no removal, nor the reverse, nor does a refusal of a
// command since replaced by revoking again; and a refusal a connection
// since replaced reports tells nothing of the new one.
// Owner: mesh::outbox.
#[test]
fn a_refused_command_holds_up_no_other() {
    let dir = tempfile::tempdir().unwrap();
    let outbox = Outbox::load(dir.path());
    let unlink_nas = PeerCommand::UnlinkPeer {
        machine: DaemonIdentity::new(
            DaemonId::new("0b4e7a1c-2d3f-4a5b-8c6d-7e8f9a0b1c2d").unwrap(),
            "nas",
        ),
        removed_at: 100,
        link: LinkId::new("1a2b3c4d5e6f7a8b"),
    };
    outbox
        .command(&[mac_named()], &revoke("phone", 100))
        .unwrap();
    outbox.command(&[mac_named()], &unlink_nas).unwrap();
    let joins = BTreeSet::from([DaemonFeature::JoinOnce]);
    let old = outbox.start_drain(&mac());
    let drain = outbox.start_drain(&mac());
    let refuse = |drain: u64, command: PeerCommand, why: &str| {
        outbox.record_stall(&mac(), drain, |stalls| {
            stalls.note_refused(command, why.to_owned());
        });
    };
    let next = || outbox.next_command(&mac(), drain, &joins);
    let mut sent = vec![next()];
    refuse(drain, revoke("phone", 100), "keyring locked");
    sent.push(next());
    refuse(drain, unlink_nas.clone(), "busy");
    sent.push(next());
    outbox
        .command(&[mac_named()], &revoke("phone", 200))
        .unwrap();
    sent.push(next());
    refuse(drain, revoke("phone", 200), "keyring locked");
    sent.push(next());
    refuse(old, unlink_nas.clone(), "from a replaced connection");
    let after_the_old_one = outbox.stall(&mac(), &unlink_nas);
    outbox.command_done(&mac(), drain, &unlink_nas);
    sent.push(next());

    assert_eq!(
        (
            sent,
            after_the_old_one,
            outbox.stall(&mac(), &revoke("phone", 200)),
        ),
        (
            vec![
                Some(revoke("phone", 100)),
                Some(unlink_nas.clone()),
                Some(revoke("phone", 100)),
                Some(revoke("phone", 200)),
                Some(unlink_nas),
                Some(revoke("phone", 200)),
            ],
            Some(CommandStall::Refused("busy".to_owned())),
            Some(CommandStall::Refused("keyring locked".to_owned())),
        )
    );
}
