use pretty_assertions::assert_eq;

use super::*;
use crate::methods::BrowserWatchId;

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
