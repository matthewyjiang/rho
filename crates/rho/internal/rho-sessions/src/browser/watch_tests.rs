use super::{Pacer, Step};
use pretty_assertions::assert_eq;

/// What reaches a watch: a frame the browser drew, acked by its own name,
/// or the client's ack of a frame by its seq.
enum Input {
    Frame(&'static str),
    Ack(u64),
}

use Input::{Ack, Frame};

fn send(frame: &'static str, seq: u64) -> Step<&'static str, &'static str> {
    Step::Send { frame, seq }
}

fn ack_browser(frame: &'static str) -> Step<&'static str, &'static str> {
    Step::AckBrowser(frame)
}

// Covers: a watch sends frames two ahead of its client's acks; the browser
// draws on, and a frame past that waits in place of an older waiting one, so
// the next ack brings the newest. An ack covers the frames before it, and one
// for a frame not yet sent, or older than the last, sends nothing extra.
// Without it a slow link queues stale frames, or a page stops updating while
// the client waits on a frame it will never get.
// Owner: browser watch pacing
#[test]
fn a_watch_sends_frames_two_ahead_of_acks_and_the_newest_when_behind() {
    let cases = [
        (
            "the browser draws on with two frames in flight",
            vec![
                (Frame("a"), vec![send("a", 1), ack_browser("a")]),
                (Frame("b"), vec![send("b", 2), ack_browser("b")]),
                (Ack(1), vec![]),
                (Frame("c"), vec![send("c", 3), ack_browser("c")]),
            ],
        ),
        (
            "a frame past the budget waits, the newest replacing the older",
            vec![
                (Frame("a"), vec![send("a", 1), ack_browser("a")]),
                (Frame("b"), vec![send("b", 2), ack_browser("b")]),
                (Frame("c"), vec![ack_browser("c")]),
                (Frame("d"), vec![ack_browser("d")]),
                (Ack(1), vec![send("d", 3)]),
                (Ack(3), vec![]),
                (Frame("e"), vec![send("e", 4), ack_browser("e")]),
            ],
        ),
        (
            "an ack covers the frames before it; future and stale acks add nothing",
            vec![
                (Frame("a"), vec![send("a", 1), ack_browser("a")]),
                (Frame("b"), vec![send("b", 2), ack_browser("b")]),
                (Ack(5), vec![]),
                (Frame("c"), vec![send("c", 3), ack_browser("c")]),
                (Frame("d"), vec![send("d", 4), ack_browser("d")]),
                (Frame("e"), vec![ack_browser("e")]),
                (Ack(1), vec![]),
                (Ack(2), vec![]),
                (Ack(4), vec![send("e", 5)]),
            ],
        ),
    ];
    for (case, inputs) in cases {
        let mut pacer = Pacer::default();
        let (inputs, expected): (Vec<_>, Vec<_>) = inputs.into_iter().unzip();
        let taken: Vec<_> = inputs
            .into_iter()
            .map(|input| match input {
                Frame(frame) => pacer.frame(frame, frame),
                Ack(seq) => pacer.acked(seq),
            })
            .collect();
        assert_eq!(taken, expected, "{case}");
    }
}

// Covers: a client that stops acking, such as a hidden panel, stops the
// browser from drawing for it; its next ack brings the newest frame that came
// and gives the browser every held ack back. Otherwise a page that keeps
// changing is encoded for nobody for as long as the watch runs, or the browser
// has fewer frames in flight, down to none, once the client is back.
// Owner: browser watch pacing
#[test]
fn a_client_that_stops_acking_holds_the_browser_until_it_acks_again() {
    let mut pacer = Pacer::default();
    let mut drawn = 0;
    // The browser draws while its frames are acked, and three more.
    let mut unacked = 0;
    while unacked < 3 {
        drawn += 1;
        assert!(drawn < 1000, "the browser should be held");
        let steps = pacer.frame(drawn, drawn);
        if !steps.contains(&Step::AckBrowser(drawn)) {
            unacked += 1;
        }
    }

    let held = (drawn - 2..=drawn).map(Step::AckBrowser);
    let expected: Vec<_> = std::iter::once(Step::Send {
        frame: drawn,
        seq: 3,
    })
    .chain(held)
    .collect();
    assert_eq!(pacer.acked(2), expected);
}
