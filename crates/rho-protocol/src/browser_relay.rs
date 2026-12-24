//! The channel between one browser watch the daemon runs and the
//! connection that started it.
//!
//! The daemon keeps the [`BrowserFrameSender`] with the watch's screencast
//! and hands the matching [`BrowserFrames`] to [`crate::serve_connection`]
//! in its [`crate::Service::watch_browser`] answer. The connection forwards
//! each frame as a [`crate::methods::BROWSER_FRAME`] notification and
//! each change of the cursor as a [`crate::methods::BROWSER_CURSOR`] one,
//! and drops the stream when it closes, which the sender sees as
//! [`BrowserFrameSender::closed`]: nobody watches any more.

use tokio::sync::{mpsc, watch};

use crate::methods::{BrowserCursorParams, BrowserFrameParams, BrowserWatchParams};

/// Opens the relay of one watch. It holds at most
/// [`BrowserWatchParams::FRAMES_IN_FLIGHT`] frames, the most the daemon
/// sends ahead of the client's acks, and the newest cursor.
///
/// NEXT_MAJOR(rho-protocol): rename browser_frames, BrowserFrameSender and BrowserFrames to browser_relay, BrowserRelaySender and BrowserRelay, now they carry cursors too.
pub fn browser_frames() -> (BrowserFrameSender, BrowserFrames) {
    let (frames, receiver) = mpsc::channel(BrowserWatchParams::FRAMES_IN_FLIGHT);
    let (cursor, cursor_receiver) = watch::channel(None);
    (
        BrowserFrameSender { frames, cursor },
        BrowserFrames {
            frames: receiver,
            cursor: cursor_receiver,
        },
    )
}

/// The daemon's end of one watch's relay.
#[derive(Debug)]
pub struct BrowserFrameSender {
    frames: mpsc::Sender<BrowserFrameParams>,
    /// The cursor last sent, which the connection writes once it changes.
    cursor: watch::Sender<Option<BrowserCursorParams>>,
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

    /// Has the connection tell the client the cursor is now `cursor`.
    /// Never waits, and does not count against the frames in flight: a
    /// cursor not yet written gives way to the next. Sending the cursor
    /// the client already shows is the caller's to skip. Once the
    /// connection is gone it does nothing, which [`Self::closed`] tells.
    pub fn send_cursor(&self, cursor: BrowserCursorParams) {
        self.cursor.send_replace(Some(cursor));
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
    /// The newest cursor, none before the first.
    cursor: watch::Receiver<Option<BrowserCursorParams>>,
}

/// What a watch's relay has for its connection to write.
#[derive(Debug, PartialEq)]
pub(crate) enum Relayed {
    Frame(BrowserFrameParams),
    Cursor(BrowserCursorParams),
}

impl BrowserFrames {
    /// The next frame, or the cursor once it changed, or `None` once the
    /// sender is gone, as when the watch ended, and every frame it sent is
    /// out.
    pub(crate) async fn next(&mut self) -> Option<Relayed> {
        tokio::select! {
            frame = self.frames.recv() => match frame {
                Some(frame) => Some(Relayed::Frame(frame)),
                // The sender is gone: its last cursor still goes, if unsent.
                None => self.unsent_cursor().await,
            },
            // Off once the sender is gone, after its last cursor.
            Ok(()) = self.cursor.changed() => Some(self.cursor_now()),
        }
    }

    /// The cursor, if the connection has not written it yet, without
    /// waiting for one.
    async fn unsent_cursor(&mut self) -> Option<Relayed> {
        // `changed` is ready at once with a cursor not yet seen, even once
        // the sender is gone.
        let unsent = tokio::select! {
            biased;
            changed = self.cursor.changed() => changed.is_ok(),
            () = std::future::ready(()) => false,
        };
        unsent.then(|| self.cursor_now())
    }

    /// The cursor the sender sent last, marked seen.
    fn cursor_now(&mut self) -> Relayed {
        Relayed::Cursor(
            self.cursor
                .borrow_and_update()
                .clone()
                .expect("only send_cursor changes the cursor, always to one"),
        )
    }
}

#[cfg(test)]
#[path = "browser_relay_tests.rs"]
mod tests;
