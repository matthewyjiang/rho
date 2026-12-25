//! A tab's frames as it draws, for someone watching it.
//!
//! A [`Screencast`] attaches a session of its own to the tab, so it neither
//! sees nor disturbs the session the tab's driver uses, and several can
//! watch one tab at once, each at its own size. The browser sends at most
//! three frames ahead of [`Screencast::ack`] (see [`FrameAck`]), so the
//! watcher paces the stream: a page that does not change sends one frame,
//! and one that does sends as fast as frames are acked, up to its frame
//! rate. An ack brings the newest frame drawn since, so a watcher that acks
//! late still sees where the page came to rest. An older browser promises
//! less: see [`StartScreencast::send_last_frame`].

use crate::cdp::page::{
    ImageFormat, ScreencastFrame, ScreencastFrameAck, ScreencastFrameMetadata, StartScreencast,
};
use crate::cdp::target::DetachFromTarget;
use crate::cdp::TargetId;
use crate::tab::Viewport;
use crate::{CdpError, Connection, EventStream, PageSession};
use base64::Engine;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::time::Instant;

/// What the browser refuses a screencast with while it swaps the tab's page:
/// from the server's answer until the new page's renderer has taken over.
/// The same session can start one right after.
const NO_ACTIVE_PAGE: &str = "Not attached to an active page";

/// How long [`Screencast::start`] waits for the page the tab is swapping in. A
/// tripwire: a swap refused screencasts for at most 29 ms more, but for as
/// long as a script kept the renderer busy (chrome-headless-shell 158). rho's
/// daemon waits for a watch that is starting before it stops, and has 4 s
/// (`DRAIN_TIMEOUT`) to save its sessions, so a longer limit could cost it
/// those.
const PAGE_LIMIT: Duration = Duration::from_secs(3);

/// The pause before asking again, about as long as the refusals of a first
/// page went on (median 3.5 to 5 ms). No call that is held until the new page
/// answers takes its place: that page's first script would hold it too, long
/// after the browser can start the screencast.
const ASK_AGAIN: Duration = Duration::from_millis(5);

/// The largest frame a watcher draws, in pixels: frames are scaled down to
/// fit it, keeping their shape, and never up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fit {
    pub max_width: u32,
    pub max_height: u32,
}

/// A screencast of one tab, as JPEG frames.
#[derive(Debug)]
pub struct Screencast {
    connection: Connection,
    page: PageSession,
    events: EventStream,
    order: Order,
}

/// One frame of a [`Screencast`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    /// The JPEG image, base64-encoded.
    pub data: String,
    /// The image's size in pixels.
    pub width: u32,
    pub height: u32,
    /// When the browser drew it, in Unix milliseconds.
    pub at: u64,
    /// The viewport it shows, in CSS pixels, when the browser said.
    pub viewport: Option<Viewport>,
    /// What acks it.
    pub ack: FrameAck,
}

/// Acks a frame: a credit for the browser to send one more. The browser
/// counts the frames it sent and has not had acked, and sends no more while
/// three are, whichever frames the acks name: every frame of a screencast
/// carries the same id (an animated page in chrome-headless-shell 158 sent
/// three unacked frames, all naming id 1, and acking id 1 twice let exactly
/// two more through). So ack each frame once, however late.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameAck(i64);

impl Screencast {
    /// Starts a screencast of tab `target` at JPEG `quality` (0 to 100),
    /// its frames scaled to `fit`. A tab that is swapping its page in is waited
    /// for, for at most 3 s. Await it to its end: dropped earlier, it leaves
    /// its session attached until the tab closes.
    pub async fn start(
        connection: &Connection,
        target: &TargetId,
        fit: Fit,
        quality: u8,
    ) -> Result<Self, CdpError> {
        let page = connection.attach(target).await?;
        let events = page.events();
        let command = StartScreencast {
            format: ImageFormat::Jpeg,
            quality,
            max_width: fit.max_width,
            max_height: fit.max_height,
            // Without it, a page that comes to rest while three frames
            // wait for their acks never shows its last change.
            send_last_frame: true,
        };
        let started = start_on_active_page(&page, &command).await;
        let screencast = Self {
            connection: connection.clone(),
            page,
            events,
            order: Order::default(),
        };
        match started {
            Ok(()) => Ok(screencast),
            Err(error) => {
                screencast.stop().await;
                Err(error)
            }
        }
    }

    /// The next frame, or `None` once the tab closed or the browser went
    /// away. A frame drawn before the last one, or whose image has no size the
    /// JPEG states, is acked and skipped. Safe to cancel: such a frame's ack is
    /// sent before this waits for its answer.
    pub async fn next(&mut self) -> Option<Frame> {
        loop {
            let event = self.events.recv().await.ok()?;
            let Some(Ok(frame)) = event.parse::<ScreencastFrame>() else {
                continue;
            };
            let ack = FrameAck(frame.session_id);
            if !self.order.take(frame.metadata.monotonic_timestamp) {
                self.ack(ack).await.ok()?;
                continue;
            }
            let Some((width, height)) = jpeg_size(&frame.data) else {
                tracing::debug!("skipped a screencast frame whose JPEG states no size");
                self.ack(ack).await.ok()?;
                continue;
            };
            let at = match frame.metadata.timestamp {
                Some(seconds) => (seconds * 1000.0) as u64,
                None => SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_or(0, |since| since.as_millis() as u64),
            };
            return Some(Frame {
                viewport: shown_viewport(&frame.metadata),
                data: frame.data,
                width,
                height,
                at,
                ack,
            });
        }
    }

    /// Lets the browser send one more frame, for the frame `ack` came with.
    pub async fn ack(&self, ack: FrameAck) -> Result<(), CdpError> {
        self.page
            .call(&ScreencastFrameAck { session_id: ack.0 })
            .await
            .map(|_| ())
    }

    /// Stops the screencast by detaching its session. The tab stays open.
    pub async fn stop(self) {
        // Best effort: a tab or browser that is gone took the session along.
        let _ = self
            .connection
            .call(&DetachFromTarget {
                session_id: self.page.session_id().clone(),
            })
            .await;
    }
}

/// Sends `command`, again while the browser refuses it with
/// [`NO_ACTIVE_PAGE`], for at most [`PAGE_LIMIT`]. Any other error ends it at
/// once, as a closed tab or a gone browser does.
async fn start_on_active_page(
    page: &PageSession,
    command: &StartScreencast,
) -> Result<(), CdpError> {
    let asked = Instant::now();
    loop {
        match page.call(command).await {
            Err(CdpError::Protocol {
                method,
                code,
                message,
            }) if message == NO_ACTIVE_PAGE => {
                let waited = asked.elapsed();
                if waited >= PAGE_LIMIT {
                    return Err(CdpError::Protocol {
                        method,
                        code,
                        message: format!(
                            "{message}, still after waiting {} s for the tab's next page",
                            waited.as_secs()
                        ),
                    });
                }
                tokio::time::sleep(ASK_AGAIN).await;
            }
            answered => return answered.map(drop),
        }
    }
}

/// Keeps a screencast's frames in the order they were drawn. The browser
/// encodes them in parallel and sends each once it is done, so about 1 in 1000
/// comes after a newer one (chrome-headless-shell 158). Were it the last, it
/// would stay on show while the page rests.
#[derive(Debug, Default)]
struct Order {
    /// When the newest frame was drawn, if the browser says.
    newest: Option<f64>,
}

impl Order {
    /// Takes a frame drawn at `drawn`, unless a newer one was taken before. A
    /// frame whose browser does not say when it drew it is always taken.
    fn take(&mut self, drawn: Option<f64>) -> bool {
        let Some(drawn) = drawn else { return true };
        if self.newest.is_some_and(|newest| drawn < newest) {
            return false;
        }
        self.newest = Some(drawn);
        true
    }
}

/// The viewport a frame shows, as its metadata states it: the size the tab
/// rendered at when it drew the frame, not the one it was last resized to.
fn shown_viewport(metadata: &ScreencastFrameMetadata) -> Option<Viewport> {
    let css = |pixels: f64| (pixels.is_finite() && pixels >= 1.0).then(|| pixels.round() as u32);
    Some(Viewport {
        width: css(metadata.device_width?)?,
        height: css(metadata.device_height?)?,
    })
}

/// The width and height a base64 JPEG states in its start-of-frame
/// segment, or `None` when it states none.
fn jpeg_size(base64: &str) -> Option<(u32, u32)> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(base64)
        .ok()?;
    let mut rest = bytes.strip_prefix(&[0xFF, 0xD8])?;
    loop {
        let [0xFF, marker, high, low, segment @ ..] = rest else {
            return None;
        };
        let length = usize::from(u16::from_be_bytes([*high, *low]));
        // Start of frame, baseline to lossless (SOF0 to SOF3): precision,
        // then height and width.
        if (0xC0..=0xC3).contains(marker) {
            let [_precision, h1, h2, w1, w2, ..] = segment else {
                return None;
            };
            let height = u16::from_be_bytes([*h1, *h2]);
            let width = u16::from_be_bytes([*w1, *w2]);
            return Some((u32::from(width), u32::from(height)));
        }
        rest = segment.get(length.checked_sub(2)?..)?;
    }
}

#[cfg(test)]
#[path = "screencast_tests.rs"]
mod tests;
