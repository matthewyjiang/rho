use std::{convert::Infallible, time::Duration};

use pretty_assertions::assert_eq;
use rho_sdk::CancellationToken;
use tokio::{
    sync::mpsc,
    task::JoinSet,
    time::{timeout, Instant},
};

use super::{carry, outlive, Halves, Signals, Stopped, Uses, REPLACED_LIMIT, SWITCH_GRACE};

/// Longer than anything here waits, on the tests' paused clock.
const FOREVER: Duration = Duration::from_secs(24 * 60 * 60);

/// A connection this daemon dialed, and what the other daemon and its users
/// here do to it.
struct Connection {
    halves: Halves,
    signals: Signals,
    uses: Uses,
    /// Held by whatever uses it.
    used: mpsc::Sender<Infallible>,
    /// Closes once this daemon's half ended.
    asking: mpsc::Receiver<Infallible>,
    /// Has the other daemon end its half.
    other_ends: CancellationToken,
}

fn dialed() -> Connection {
    let (alive, asking) = mpsc::channel(1);
    let other_ends = CancellationToken::new();
    let mut halves = Halves::default();
    halves.asking.spawn(async move {
        let _alive = alive;
        std::future::pending().await
    });
    halves.answering.spawn({
        let other_ends = other_ends.clone();
        async move { other_ends.cancelled().await }
    });
    let (used, uses) = mpsc::channel(1);
    Connection {
        halves,
        signals: Signals {
            close: CancellationToken::new(),
            replaced: CancellationToken::new(),
            forgotten: CancellationToken::new(),
            stop: CancellationToken::new(),
        },
        uses: Uses(uses),
        used,
        asking,
        other_ends,
    }
}

// Covers: a connection whose other daemon stopped asking on it, as one of an
// older rho does at once when it switches, stays the link until the new
// connection replaces it, and says so at once, but not for good if none
// does.
// Owner: mesh::supervisor connection lifetime.
#[tokio::test(start_paused = true)]
async fn a_connection_stays_the_link_until_replaced_once_the_other_daemon_switched() {
    let just_in_time = SWITCH_GRACE - Duration::from_millis(1);
    let cases = [
        (Some(just_in_time), (Stopped::Replaced, just_in_time)),
        (None, (Stopped::GivenUp, SWITCH_GRACE)),
    ];
    for (replaced_after, expected) in cases {
        let Connection {
            mut halves,
            signals,
            other_ends,
            asking: _asking,
            ..
        } = dialed();
        let mut upkeep = JoinSet::new();
        upkeep.spawn(std::future::pending());
        other_ends.cancel();
        if let Some(after) = replaced_after {
            let replaced = signals.replaced.clone();
            tokio::spawn(async move {
                tokio::time::sleep(after).await;
                replaced.cancel();
            });
        }
        let began = Instant::now();
        let mut given_up = None;
        let stopped = carry(&mut halves, upkeep, &signals, || {
            given_up = Some(began.elapsed());
        })
        .await;
        assert_eq!(
            ((stopped, began.elapsed()), given_up),
            (expected, Some(Duration::ZERO)),
            "replaced after {replaced_after:?}"
        );
    }
}

// Covers: a replaced connection keeps this daemon's half until nothing here
// uses it, and the other's until the other daemon ends it, so neither's
// requests are cut off by the switch.
// Owner: mesh::supervisor connection lifetime.
#[tokio::test(start_paused = true)]
async fn a_replaced_connection_ends_each_half_once_its_daemon_is_done() {
    let Connection {
        halves,
        signals,
        uses,
        used,
        mut asking,
        other_ends,
    } = dialed();
    let mut outliving =
        tokio::spawn(async move { outlive(halves, uses, &signals, "workstation").await });
    let within = REPLACED_LIMIT / 4;

    assert!(timeout(within, asking.recv()).await.is_err());
    drop(used);
    assert_eq!(timeout(within, asking.recv()).await, Ok(None));
    assert!(timeout(within, &mut outliving).await.is_err());
    other_ends.cancel();
    timeout(within, outliving).await.unwrap().unwrap();
}

// Covers: a replaced connection something never lets go of ends all the
// same, at its limit, and at once when its machine is unlinked.
// Owner: mesh::supervisor connection lifetime.
#[tokio::test(start_paused = true)]
async fn a_replaced_connection_never_let_go_of_still_ends() {
    for (unlinked, expected) in [(false, REPLACED_LIMIT), (true, Duration::ZERO)] {
        let Connection {
            halves,
            signals,
            uses,
            used: _used,
            mut asking,
            ..
        } = dialed();
        if unlinked {
            signals.forgotten.cancel();
        }
        let began = Instant::now();
        timeout(FOREVER, outlive(halves, uses, &signals, "workstation"))
            .await
            .unwrap();
        assert_eq!(asking.recv().await, None);
        assert_eq!(began.elapsed(), expected, "unlinked: {unlinked}");
    }
}
