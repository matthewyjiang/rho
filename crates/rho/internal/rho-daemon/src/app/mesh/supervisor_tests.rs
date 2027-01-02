use std::{
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

use pretty_assertions::assert_eq;
use rho_protocol::{
    AwayReason, BridgeToken, Client, ClientHello, ClientInfo, DaemonId, DaemonIdentity, LinkOpener,
    LinkState, PROTOCOL_VERSION,
};
use rho_sdk::CancellationToken;
use serde_json::json;
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader, DuplexStream};

use super::{
    super::{
        dial_budget::{DialStop, Stalled},
        received::Received,
        store::{DialToken, Finish, LinkSet},
    },
    answers, replaces, DialFailed, Down, Halves, LinkUnavailable, Links, Loaded, Opened, Outbox,
    Peers, ThisMachine,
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

/// A daemon's end of a connection: takes the hello, and answers whatever
/// comes after it with an error, as a daemon that knows no such method.
async fn answer(stream: DuplexStream) {
    let (read, mut write) = tokio::io::split(stream);
    let mut lines = BufReader::new(read).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        let request: serde_json::Value = serde_json::from_str(&line).unwrap();
        let mut answer = json!({"jsonrpc": "2.0", "id": request["id"]});
        if request["method"] == "rho/hello" {
            answer["result"] = json!({
                "protocol": PROTOCOL_VERSION,
                "daemon": {"version": "test", "pid": 1, "build": "test"},
                "identity": {"id": "67e55044-10b1-426f-9247-bb680e5fe0c8", "name": "test"},
            });
        } else {
            answer["error"] = json!({"code": -32601, "message": "no such method"});
        }
        if write
            .write_all(format!("{answer}\n").as_bytes())
            .await
            .is_err()
        {
            return;
        }
    }
}

/// A connection `dialer` opened, on which the other daemon asks until
/// `other_ends` when this one dialed it.
async fn opened(opened_by: LinkOpener, dialer: &str, other_ends: &CancellationToken) -> Opened {
    let reached = Instant::now();
    let (near, far) = tokio::io::duplex(64 * 1024);
    let mut halves = Halves::default();
    halves.asking.spawn(answer(far));
    let (handshake, io) = Client::handshake_with_io(
        near,
        ClientHello::agent(ClientInfo {
            name: "test".to_owned(),
            version: "0".to_owned(),
        }),
    );
    halves.asking.spawn(io);
    let (client, notifications, answered) = handshake.await.unwrap();
    if opened_by == LinkOpener::ThisMachine {
        let other_ends = other_ends.clone();
        halves
            .answering
            .spawn(async move { other_ends.cancelled().await });
    }
    Opened {
        client,
        notifications,
        opened_by,
        dialer: DaemonId::new(dialer).unwrap(),
        pid: answered.daemon.pid,
        reached,
        halves,
        close: CancellationToken::new(),
    }
}

/// The links of the daemon with the lower id, linked with the one with the
/// higher, whose bridge it doesn't know, so it dials nothing itself.
async fn linked_with_the_higher(state_dir: &Path) -> Links {
    fn identity(id: &str, name: &str) -> DaemonIdentity {
        DaemonIdentity::new(DaemonId::new(id).unwrap(), name)
    }
    let load = || {
        let token = |digit: &str| -> BridgeToken {
            format!("rho_daemon_{}", digit.repeat(64)).parse().unwrap()
        };
        let mut links = LinkSet::default();
        let its_token = token("1");
        links
            .redeemed(identity(HIGHER, "workstation"), &its_token, 0)
            .unwrap();
        links.finished(
            its_token.secret(),
            Finish {
                dial_token: DialToken::from(&token("2")),
                url: None,
                may_there: None,
            },
            0,
        );
        Ok(Loaded {
            links,
            vouches_accepted: false,
        })
    };
    let links = Links::new(
        ThisMachine::new(state_dir.to_owned(), identity(LOWER, "laptop")),
        Arc::new(load),
        Outbox::load(state_dir),
        Received::load(state_dir),
        Arc::new(|_, _| {}),
        Arc::new(|_| Box::pin(async {})),
    );
    links.reload().await.unwrap();
    links
}

// Covers: a daemon whose peer stopped asking on their connection, as one
// that woke from sleep and dials again, tells its dial loop at once to dial
// too and takes whichever connection comes up next, though the peer has the
// higher id, while what runs on the one given up still finishes.
// Owner: mesh::supervisor.
#[tokio::test]
async fn a_connection_the_other_daemon_gave_up_gives_way_to_any() {
    let higher = DaemonId::new(HIGHER).unwrap();
    for (next_by, dialer) in [(LinkOpener::Peer, HIGHER), (LinkOpener::ThisMachine, LOWER)] {
        let dir = tempfile::tempdir().unwrap();
        let links = linked_with_the_higher(dir.path()).await;
        let (gives_up, stays) = (CancellationToken::new(), CancellationToken::new());
        links.install(
            &higher,
            opened(LinkOpener::ThisMachine, LOWER, &gives_up).await,
        );
        let running = links.link(&higher).unwrap();
        let mut up = links.peers().by_id[&higher].up.subscribe();

        gives_up.cancel();
        tokio::time::timeout(Duration::from_secs(30), up.wait_for(|up| !up))
            .await
            .expect("the dial loop hears that the connection was given up")
            .unwrap();
        links.install(&higher, opened(next_by, dialer, &stays).await);

        let next = links.link(&higher).unwrap();
        assert_eq!(
            (
                links.view(&higher).opened_by,
                Arc::ptr_eq(&next.client, &running.client),
                *up.borrow(),
                answers(&running.client).await,
            ),
            (Some(next_by), false, true, true),
            "next opened by {next_by:?}"
        );
        links.stop();
    }
}

/// How `links` show `machine`, without when, which is the clock's.
fn shown(links: &Links, machine: &DaemonId) -> LinkState {
    match links.view(machine).state {
        LinkState::Online { .. } => LinkState::Online {
            since: 0,
            rtt_ms: None,
        },
        LinkState::Asleep { reason, .. } => LinkState::Asleep { since: 0, reason },
        LinkState::Unreachable { .. } => LinkState::Unreachable { since: 0 },
        state => state,
    }
}

/// A connection the machine with the lower id opened, which the two keep
/// over one the higher id opened.
async fn opened_by_the_lower() -> Opened {
    opened(LinkOpener::ThisMachine, LOWER, &CancellationToken::new()).await
}

/// A connection the machine with the higher id opened.
async fn opened_by_the_higher() -> Opened {
    opened(LinkOpener::Peer, HIGHER, &CancellationToken::new()).await
}

/// Ends the connection `close` closes, once the links heard of it.
async fn end(links: &Links, machine: &DaemonId, close: &CancellationToken) {
    let mut up = links.peers().by_id[machine].up.subscribe();
    close.cancel();
    tokio::time::timeout(Duration::from_secs(30), up.wait_for(|up| !up))
        .await
        .expect("the links hear that the connection ended")
        .unwrap();
}

// Covers: a machine whose daemon says it is stopping while it still opens
// another connection shows stopped, not online and then unreachable, though
// that connection comes up after the goodbye, or after the one the goodbye
// came on ended. A daemon started since shows online at once, even with the
// same pid and whoever dialed, and stays so as a connection to the one
// before still comes up; so does one that said it goes to sleep and connects again.
// Owner: mesh::supervisor.
#[tokio::test]
async fn a_goodbye_of_a_stopping_daemon_holds_for_what_it_was_still_opening() {
    #[derive(Clone, Copy, Debug)]
    enum Next {
        /// Reached the daemon that says the goodbye before it did.
        Opening,
        /// The same, but up only once the first connection ended.
        OpeningPastTheFirst,
        /// Reached a daemon of another pid, before a goodbye that came late.
        AnotherPid,
        /// Reached a daemon with the same pid after the goodbye, as once a
        /// container started again.
        SamePidLater,
        /// As the first, but up only after one to the next daemon.
        OpeningPastANewer,
        /// To the next daemon, as the one the goodbye came on, which this
        /// machine opened, hasn't ended here yet.
        PastOneNotEnded,
    }
    let stopped = || LinkState::Asleep {
        since: 0,
        reason: AwayReason::Stopping,
    };
    let online = || LinkState::Online {
        since: 0,
        rtt_ms: None,
    };
    let unreachable = || LinkState::Unreachable { since: 0 };
    // What the goodbye says and which connection comes up next: how the
    // machine shows then, and once that ended.
    let cases = [
        (AwayReason::Stopping, Next::Opening, (stopped(), stopped())),
        (
            AwayReason::Stopping,
            Next::OpeningPastTheFirst,
            (stopped(), stopped()),
        ),
        (
            AwayReason::Stopping,
            Next::AnotherPid,
            (online(), unreachable()),
        ),
        (
            AwayReason::Stopping,
            Next::SamePidLater,
            (online(), unreachable()),
        ),
        (
            AwayReason::Stopping,
            Next::OpeningPastANewer,
            (online(), unreachable()),
        ),
        (
            AwayReason::Stopping,
            Next::PastOneNotEnded,
            (online(), unreachable()),
        ),
        (AwayReason::Sleep, Next::Opening, (online(), unreachable())),
    ];
    let higher = DaemonId::new(HIGHER).unwrap();
    for (reason, next, expected) in cases {
        let dir = tempfile::tempdir().unwrap();
        let links = linked_with_the_higher(dir.path()).await;
        let first = match next {
            Next::PastOneNotEnded => opened_by_the_lower().await,
            _ => opened_by_the_higher().await,
        };
        let first_close = first.close.clone();
        links.install(&higher, first);

        let mut opening = opened_by_the_higher().await;
        let mut close = opening.close.clone();
        links.note_away(&higher, reason);
        match next {
            Next::Opening => {}
            Next::OpeningPastTheFirst => end(&links, &higher, &first_close).await,
            Next::AnotherPid => opening.pid += 1,
            Next::SamePidLater | Next::PastOneNotEnded => {
                opening = opened_by_the_higher().await;
                close = opening.close.clone();
            }
            Next::OpeningPastANewer => {
                let since = opened_by_the_higher().await;
                close = since.close.clone();
                links.install(&higher, since);
            }
        }
        links.install(&higher, opening);
        let once_up = shown(&links, &higher);
        end(&links, &higher, &close).await;

        assert_eq!(
            (once_up, shown(&links, &higher)),
            expected,
            "{reason:?}, {next:?}"
        );
        links.stop();
    }
}

// Covers: a daemon that said it is stopping but still answers on the
// connection it was opening, long after, shows online again.
// Owner: mesh::supervisor.
#[tokio::test(start_paused = true)]
async fn a_daemon_that_did_not_stop_shows_online_on_what_it_was_opening() {
    let higher = DaemonId::new(HIGHER).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let links = linked_with_the_higher(dir.path()).await;
    links.install(&higher, opened_by_the_higher().await);
    let opening = opened_by_the_higher().await;
    links.note_away(&higher, AwayReason::Stopping);
    links.install(&higher, opening);
    let at_first = shown(&links, &higher);

    // timing-ok: the paused clock passes `AWAY_CHECK` (45 s) at once.
    tokio::time::sleep(Duration::from_secs(60)).await;

    assert_eq!(
        (at_first, shown(&links, &higher)),
        (
            LinkState::Asleep {
                since: 0,
                reason: AwayReason::Stopping
            },
            LinkState::Online {
                since: 0,
                rtt_ms: None
            }
        )
    );
    links.stop();
}
