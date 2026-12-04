use pretty_assertions::assert_eq;

use super::*;
use crate::methods::{BrowserCursor, BrowserWatchId};

fn frame(seq: u64) -> BrowserFrameParams {
    BrowserFrameParams::new(BrowserWatchId::new("w1"), seq, "image/jpeg", "", 1, 1, 0)
}

// Covers: the relay takes no more than FRAMES_IN_FLIGHT unwritten frames
// and refuses the next without waiting, and refuses every frame once the
// connection is gone, so the daemon's screencast never blocks or queues.
// Owner: browser frame relay.
#[test]
fn the_relay_refuses_frames_past_its_budget_or_without_a_connection() {
    let (sender, frames) = browser_frames();
    let past_budget = (1..=BrowserWatchParams::FRAMES_IN_FLIGHT as u64 + 1)
        .map(|seq| sender.send(frame(seq)))
        .collect::<Vec<_>>();
    drop(frames);
    let gone = sender.send(frame(4));

    assert_eq!(
        (past_budget, gone),
        (
            vec![Ok(()), Ok(()), Err(FrameRefused::Full)],
            Err(FrameRefused::Closed)
        )
    );
}

fn cursor(cursor: BrowserCursor) -> BrowserCursorParams {
    BrowserCursorParams::new(BrowserWatchId::new("w1"), cursor)
}

// Covers: a cursor goes even while the frames in flight fill the relay, a
// cursor the connection has not written gives way to the next, and what
// the sender sent before it went, its cursor too, still goes. Otherwise
// the cursor lags behind frames the client has not acked, a moving
// pointer queues cursors already out of date, or the last cursor is lost
// to whichever the relay happens to look at first.
// Owner: browser frame relay.
#[tokio::test]
async fn the_relay_sends_the_newest_cursor_beside_full_frames() {
    let (sender, mut frames) = browser_frames();
    for seq in 1..=BrowserWatchParams::FRAMES_IN_FLIGHT as u64 {
        sender.send(frame(seq)).unwrap();
    }
    sender.send_cursor(cursor(BrowserCursor::Text));
    sender.send_cursor(cursor(BrowserCursor::Pointer));
    drop(sender);
    let mut relayed = Vec::new();
    while let Some(next) = frames.next().await {
        relayed.push(next);
    }

    // Frames and the cursor have no order between them.
    let (cursors, sent): (Vec<_>, Vec<_>) = relayed
        .into_iter()
        .partition(|relayed| matches!(relayed, Relayed::Cursor(_)));
    assert_eq!(
        (cursors, sent),
        (
            vec![Relayed::Cursor(cursor(BrowserCursor::Pointer))],
            vec![Relayed::Frame(frame(1)), Relayed::Frame(frame(2))]
        )
    );
}
