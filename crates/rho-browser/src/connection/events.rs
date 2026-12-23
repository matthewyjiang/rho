//! Event subscriptions: one bounded queue per subscriber, cut off with
//! [`StreamEnd::Lagged`] when it falls too far behind.

use super::Event;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio::sync::mpsc;
use tokio::sync::mpsc::error::{TryRecvError, TrySendError};

/// How many events a subscriber may fall behind before it is cut off with
/// [`StreamEnd::Lagged`]. Loading github.com/rust-lang/rust with the `Page`,
/// `Network` and `Runtime` domains on sent 959 events to its session within
/// 3 s of the load event (chrome-headless-shell 158, Linux); this holds four
/// times that. Each subscriber's queue is allocated as it fills and freed as
/// it drains, so the capacity costs nothing until a subscriber falls behind.
pub const EVENT_BUFFER: usize = 4096;

/// A subscription to the events of the browser or of one attached session.
#[derive(Debug)]
pub struct EventStream {
    receiver: mpsc::Receiver<Arc<Event>>,
    lagged: Arc<AtomicBool>,
}

/// Why an [`EventStream`] ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum StreamEnd {
    /// The session detached or the connection closed.
    #[error("the event stream closed")]
    Closed,
    /// The subscriber fell [`EVENT_BUFFER`] events behind and was cut off.
    /// Subscribe again, and recover what was missed from the page's current
    /// state.
    #[error("the event stream fell {EVENT_BUFFER} events behind and was cut off")]
    Lagged,
}

impl EventStream {
    /// The next event. Events queued before the stream ended still arrive
    /// first.
    pub async fn recv(&mut self) -> Result<Arc<Event>, StreamEnd> {
        match self.receiver.recv().await {
            Some(event) => Ok(event),
            None if self.lagged.load(Ordering::Acquire) => Err(StreamEnd::Lagged),
            None => Err(StreamEnd::Closed),
        }
    }
}

impl EventStream {
    /// How many events are queued.
    pub(crate) fn waiting(&self) -> usize {
        self.receiver.len()
    }

    /// The next event already queued, if any, without waiting for one.
    pub(crate) fn queued(&mut self) -> Result<Option<Arc<Event>>, StreamEnd> {
        match self.receiver.try_recv() {
            Ok(event) => Ok(Some(event)),
            Err(TryRecvError::Empty) => Ok(None),
            Err(TryRecvError::Disconnected) if self.lagged.load(Ordering::Acquire) => {
                Err(StreamEnd::Lagged)
            }
            Err(TryRecvError::Disconnected) => Err(StreamEnd::Closed),
        }
    }
}

/// The connection's side of one [`EventStream`].
pub(super) struct Subscriber {
    events: mpsc::Sender<Arc<Event>>,
    lagged: Arc<AtomicBool>,
}

impl Subscriber {
    /// Whether this subscriber dropped its stream.
    pub(super) fn is_gone(&self) -> bool {
        self.events.is_closed()
    }

    /// Queues `event`, or reports that this subscriber is gone: it dropped
    /// its stream, or fell [`EVENT_BUFFER`] events behind and is cut off.
    pub(super) fn deliver(&self, event: &Arc<Event>) -> bool {
        match self.events.try_send(Arc::clone(event)) {
            Ok(()) => true,
            Err(TrySendError::Full(_)) => {
                self.lagged.store(true, Ordering::Release);
                false
            }
            Err(TrySendError::Closed(_)) => false,
        }
    }
}

/// A new subscription. Dropping the [`Subscriber`] without delivering ends
/// the stream at once.
pub(super) fn channel() -> (Subscriber, EventStream) {
    let (events, receiver) = mpsc::channel(EVENT_BUFFER);
    let lagged = Arc::new(AtomicBool::new(false));
    let subscriber = Subscriber {
        events,
        lagged: Arc::clone(&lagged),
    };
    (subscriber, EventStream { receiver, lagged })
}
