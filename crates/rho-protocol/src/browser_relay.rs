//! The channel between one browser watch the daemon runs and the
//! connection that started it.
//!
//! The daemon keeps the [`BrowserFrameSender`] with the watch's screencast
//! and hands the matching [`BrowserFrames`] to [`crate::serve_connection`]
//! in its [`crate::Service::watch_browser`] answer. The connection forwards
//! each frame as a [`crate::methods::BROWSER_FRAME`] notification, and
//! drops the stream when it closes, which the sender sees as
//! [`BrowserFrameSender::closed`]: nobody watches any more.

use tokio::sync::mpsc;

use crate::methods::{BrowserFrameParams, BrowserWatchParams};

/// Opens the relay of one watch. It holds at most
/// [`BrowserWatchParams::FRAMES_IN_FLIGHT`] frames, the most the daemon
/// sends ahead of the client's acks.
pub fn browser_frames() -> (BrowserFrameSender, BrowserFrames) {
    let (frames, receiver) = mpsc::channel(BrowserWatchParams::FRAMES_IN_FLIGHT);
    (
        BrowserFrameSender { frames },
        BrowserFrames { frames: receiver },
    )
}

/// The daemon's end of one watch's relay.
#[derive(Debug)]
pub struct BrowserFrameSender {
    frames: mpsc::Sender<BrowserFrameParams>,
}

/// Why [`BrowserFrameSender::send`] did not take a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum FrameRefused {
    /// [`BrowserWatchParams::FRAMES_IN_FLIGHT`] frames wait to be written:
    /// the daemon sent more than the client's acks allow.
    #[error(
        "{} frames already wait to be written",
        BrowserWatchParams::FRAMES_IN_FLIGHT
    )]
    Full,
    /// The connection is gone.
    #[error("the watch's connection is gone")]
    Closed,
}

impl BrowserFrameSender {
    /// Queues `frame` for the watch's connection, without waiting.
    pub fn send(&self, frame: BrowserFrameParams) -> Result<(), FrameRefused> {
        self.frames.try_send(frame).map_err(|error| match error {
            mpsc::error::TrySendError::Full(_) => FrameRefused::Full,
            mpsc::error::TrySendError::Closed(_) => FrameRefused::Closed,
        })
    }

    /// Resolves once the connection that started the watch is gone.
    pub async fn closed(&self) {
        self.frames.closed().await;
    }
}

/// The connection's end of one watch's relay.
#[derive(Debug)]
pub struct BrowserFrames {
    frames: mpsc::Receiver<BrowserFrameParams>,
}

impl BrowserFrames {
    /// The next frame, or `None` once the sender is gone, as when the watch
    /// ended.
    pub(crate) async fn next(&mut self) -> Option<BrowserFrameParams> {
        self.frames.recv().await
    }
}

#[cfg(test)]
#[path = "browser_relay_tests.rs"]
mod tests;
