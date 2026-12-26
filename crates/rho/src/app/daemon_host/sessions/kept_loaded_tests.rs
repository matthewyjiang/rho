use std::time::Duration;

use pretty_assertions::assert_eq;
use tokio::time::Instant;

use super::{
    KeptBy::{self, AwaitedWord, BackgroundWork, OwedWord, RuntimeInUse, Turn},
    KeptLoaded,
    KeptLong::{self, Ended, Still},
};

// Covers: a session that waits for days fills the log, a line a sweep or a
// turn, or a wait that turns interrupt is never logged, or never ends; and a
// long turn, which hides whether background work runs, is blamed on such work.
// Owner: the idle unload's log (unit).
#[test]
fn a_long_wait_is_logged_once_as_it_got_long_and_once_as_it_ended() {
    let start = Instant::now();
    let minutes = |minutes: u64| Duration::from_secs(minutes * 60);
    let still = |by, so_far| Still {
        by,
        so_far: minutes(so_far),
    };
    let ended = |by, after| Ended {
        by,
        after: minutes(after),
    };
    // Each case: (minute of the sweep, what it found, what it logs).
    type Sweeps = Vec<(u64, &'static [KeptBy], Vec<KeptLong>)>;
    let cases: [Sweeps; 4] = [
        vec![
            (0, &[AwaitedWord], vec![]),
            (30, &[Turn, AwaitedWord], vec![]),
            (59, &[AwaitedWord], vec![]),
            // It waited on through the turn, which itself was short.
            (60, &[Turn, AwaitedWord], vec![still(AwaitedWord, 60)]),
            (61, &[OwedWord, AwaitedWord], vec![]),
            (
                121,
                &[OwedWord],
                vec![ended(AwaitedWord, 121), still(OwedWord, 60)],
            ),
            // One that came back starts over.
            (122, &[OwedWord, AwaitedWord], vec![]),
            (181, &[], vec![ended(OwedWord, 120)]),
        ],
        // A turn alone.
        vec![
            (0, &[Turn, RuntimeInUse], vec![]),
            (60, &[Turn, RuntimeInUse], vec![still(Turn, 60)]),
            (61, &[], vec![ended(Turn, 61)]),
        ],
        // A reload of its MCP servers that hangs, which no turn explains.
        vec![
            (0, &[RuntimeInUse], vec![]),
            (60, &[RuntimeInUse], vec![still(RuntimeInUse, 60)]),
            // A prompt that waits for it doesn't end it.
            (70, &[Turn, RuntimeInUse], vec![]),
            (80, &[], vec![ended(RuntimeInUse, 80)]),
        ],
        // Background work that a turn hides for a while.
        vec![
            (0, &[BackgroundWork], vec![]),
            (30, &[Turn, RuntimeInUse], vec![]),
            (60, &[Turn, RuntimeInUse], vec![]),
            (61, &[BackgroundWork], vec![still(BackgroundWork, 61)]),
            (62, &[Turn, RuntimeInUse], vec![]),
            (70, &[], vec![ended(BackgroundWork, 70)]),
        ],
    ];

    for sweeps in cases {
        let mut kept = KeptLoaded::default();
        let logged: Vec<_> = sweeps
            .iter()
            .map(|(minute, by, _)| kept.found(by, start + minutes(*minute)))
            .collect();

        let logs: Vec<_> = sweeps.into_iter().map(|(_, _, logs)| logs).collect();
        assert_eq!(logged, logs);
    }
}
