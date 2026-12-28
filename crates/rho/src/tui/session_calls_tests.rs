use std::time::{Duration, Instant};

use pretty_assertions::assert_eq;
use rho_protocol::SessionId;

use super::{CallCount, SessionCalls, ELSEWHERE, GRACE};
use crate::tui::{
    session_states::{Call, Calling},
    UserWait,
};

fn calling(session: &str, call: Call) -> Calling {
    Calling {
        session: SessionId::new(session),
        name: session.to_owned(),
        counted: true,
        call,
        newest_at_ms: None,
    }
}

/// `session` with something on its surfaces that waits since `newest_at_ms`.
fn board(session: &str, newest_at_ms: u64) -> Calling {
    Calling {
        newest_at_ms: Some(newest_at_ms),
        ..asks(session, &[])
    }
}

/// [`board`], while the session calls as `calling` says.
fn beside(newest_at_ms: u64, calling: Calling) -> Calling {
    Calling {
        newest_at_ms: Some(newest_at_ms),
        ..calling
    }
}

fn uncounted(calling: Calling) -> Calling {
    Calling {
        counted: false,
        ..calling
    }
}

fn asks(session: &str, requests: &[u64]) -> Calling {
    calling(
        session,
        Call::NeedsYou {
            requests: requests.to_vec(),
            wait: UserWait::Approval,
        },
    )
}

fn failed(session: &str) -> Calling {
    calling(session, Call::Failed { ended_at_ms: 1 })
}

fn done(session: &str, ended_at_ms: u64) -> Calling {
    calling(
        session,
        Call::Done {
            ended_at_ms,
            for_person: true,
        },
    )
}

fn woken(session: &str) -> Calling {
    calling(
        session,
        Call::Done {
            ended_at_ms: 1,
            for_person: false,
        },
    )
}

// Covers: the count names the strongest reason alone and leaves out the open
// session and one that is not counted, while the title's
// counts every session that asks.
// Owner: session calls (pure)
#[test]
fn counts_the_strongest_reason() {
    let cases = [
        (vec![], None, 0),
        (
            vec![done("a", 1), done("b", 1)],
            Some(CallCount::Done(2)),
            0,
        ),
        (
            vec![done("a", 1), failed("b")],
            Some(CallCount::Failed(1)),
            0,
        ),
        (
            vec![
                done("a", 1),
                failed("b"),
                asks("c", &[1]),
                asks("open", &[1]),
            ],
            Some(CallCount::NeedYou(1)),
            2,
        ),
        (vec![asks("open", &[1])], None, 1),
        (
            vec![uncounted(failed("chat")), done("a", 1)],
            Some(CallCount::Done(1)),
            0,
        ),
    ];
    for (now, count, need_you) in cases {
        let mut calls = SessionCalls::default();
        calls.update(Some(now.clone()), Instant::now());
        assert_eq!(
            (calls.count_but(Some("open")), calls.need_you()),
            (count, need_you),
            "{now:?}"
        );
    }
}

// Covers: only a call that starts while followed is told, once, after a
// moment and if it still stands, sooner in the TUI that shows its session,
// and at once, to claim it, in a focused terminal.
// Owner: session calls (pure)
#[test]
fn tells_each_new_call_once_while_it_stands() {
    let start = Instant::now();
    let soon = GRACE / 2;
    let late = GRACE + ELSEWHERE;
    // What the daemon says, one after another, and what is told that long
    // after.
    type Case = (
        &'static str,
        Vec<Vec<Calling>>,
        bool,
        Duration,
        Vec<Calling>,
    );
    let cases: [Case; 23] = [
        (
            "stood before",
            vec![vec![asks("a", &[1])]],
            false,
            late,
            vec![],
        ),
        (
            "asks",
            vec![vec![], vec![asks("a", &[1])]],
            false,
            late,
            vec![asks("a", &[1])],
        ),
        (
            "not told at once",
            vec![vec![], vec![asks("a", &[1])]],
            false,
            soon,
            vec![],
        ),
        (
            "the open session first",
            vec![vec![], vec![asks("a", &[1]), asks("open", &[1])]],
            false,
            GRACE,
            vec![asks("open", &[1])],
        ),
        (
            "claimed at once in a focused terminal",
            vec![vec![], vec![asks("a", &[1])]],
            true,
            Duration::ZERO,
            vec![asks("a", &[1])],
        ),
        (
            "uncounted, so claimed focused only where it is open",
            vec![
                vec![],
                vec![uncounted(done("chat", 1)), uncounted(done("open", 1))],
            ],
            true,
            Duration::ZERO,
            vec![uncounted(done("open", 1))],
        ),
        (
            "uncounted, in an unfocused terminal",
            vec![vec![], vec![uncounted(done("chat", 1))]],
            false,
            late,
            vec![uncounted(done("chat", 1))],
        ),
        (
            "answered, or seen, meanwhile",
            vec![vec![], vec![asks("a", &[1]), done("b", 1)], vec![]],
            false,
            late,
            vec![],
        ),
        (
            "a follow-up ended after it",
            vec![vec![], vec![done("a", 1)], vec![], vec![done("a", 2)]],
            false,
            late,
            vec![done("a", 2)],
        ),
        (
            "one of two asks was answered",
            vec![vec![asks("a", &[1, 2])], vec![asks("a", &[1])]],
            false,
            late,
            vec![],
        ),
        (
            "the newer was answered before either was told",
            vec![
                vec![],
                vec![asks("a", &[1])],
                vec![asks("a", &[1, 2])],
                vec![asks("a", &[1])],
            ],
            false,
            late,
            vec![asks("a", &[1])],
        ),
        (
            "an older ask another session held came back",
            vec![vec![asks("a", &[5])], vec![asks("a", &[3, 5])]],
            false,
            late,
            vec![asks("a", &[3, 5])],
        ),
        (
            "a turn no person waits on",
            vec![vec![], vec![woken("a"), woken("open")]],
            false,
            late,
            vec![woken("open")],
        ),
        (
            "failed after it asked",
            vec![vec![asks("a", &[1])], vec![failed("a")]],
            false,
            late,
            vec![failed("a")],
        ),
        (
            "something waits on its surfaces",
            vec![vec![], vec![board("a", 1)]],
            false,
            late,
            vec![board("a", 1)],
        ),
        (
            "another began to wait",
            vec![vec![board("a", 1)], vec![board("a", 2)]],
            false,
            late,
            vec![board("a", 2)],
        ),
        (
            "acted on, and waits again after the turn",
            vec![vec![board("a", 1)], vec![], vec![board("a", 1)]],
            false,
            late,
            vec![],
        ),
        (
            "the open session's turn left it and ended",
            vec![vec![], vec![board("open", 1), done("open", 1)]],
            false,
            GRACE,
            vec![board("open", 1), done("open", 1)],
        ),
        (
            "the open session's next turn ended beside it",
            vec![
                vec![board("open", 1)],
                vec![board("open", 1), done("open", 1)],
            ],
            false,
            GRACE,
            vec![done("open", 1)],
        ),
        (
            "another session's turn ended beside it",
            vec![vec![board("a", 1)], vec![board("a", 1), done("a", 1)]],
            false,
            late,
            vec![],
        ),
        (
            "the same in a focused terminal",
            vec![vec![board("a", 1)], vec![board("a", 1), done("a", 1)]],
            true,
            Duration::ZERO,
            vec![done("a", 1)],
        ),
        (
            "an ask beside it was answered before it was told",
            vec![
                vec![board("a", 1)],
                vec![beside(1, asks("a", &[1]))],
                vec![board("a", 1)],
            ],
            false,
            late,
            vec![],
        ),
        (
            "its turn failed and the next began before either was told",
            vec![
                vec![],
                vec![board("a", 1)],
                vec![beside(1, failed("a"))],
                vec![board("a", 1)],
            ],
            false,
            late,
            vec![board("a", 1)],
        ),
    ];
    for (case, said, focused, after, expected) in cases {
        let mut calls = SessionCalls::default();
        for calling in said {
            calls.update(Some(calling), start);
        }
        let now = start + after;
        assert_eq!(
            calls.take_due(Some("open"), focused, now),
            expected,
            "{case}"
        );
        assert_eq!(
            calls.take_due(Some("open"), focused, now),
            vec![],
            "{case}: again"
        );
    }
}

// Covers: a lost connection forgets what stood, so what the next one says
// first is not news.
// Owner: session calls (pure)
#[test]
fn a_new_connection_starts_over() {
    let start = Instant::now();
    let mut calls = SessionCalls::default();
    calls.update(Some(vec![]), start);
    calls.update(None, start);
    assert_eq!((calls.followed(), calls.count_but(None)), (false, None));
    calls.update(Some(vec![failed("a")]), start);
    assert_eq!(
        calls.take_due(None, /*focused*/ false, start + GRACE + ELSEWHERE),
        vec![]
    );
}
