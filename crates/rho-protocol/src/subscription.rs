//! The channel between one session's live events and one attached client
//! (#1657).
//!
//! The daemon keeps a [`Publisher`] per attached client and hands the
//! matching [`Subscription`] to [`crate::serve_connection`] in its
//! [`crate::Service::attach_session`] answer. The connection forwards the
//! subscription's events as [`crate::methods::SESSION_EVENT`] notifications.

use std::{
    fmt,
    sync::{Arc, OnceLock},
};

use tokio::sync::mpsc::{
    self,
    error::{TryRecvError, TrySendError},
};

use crate::{
    display::NotificationInfo,
    methods::{DetachReason, EntryId, HistoryEvent, MessageOrigin, Seq, SessionEvent},
};

/// Opens a subscription that first sends `replay`, the events a client
/// attaching or reattaching has not seen, then holds up to `backlog` live
/// events its connection has not yet taken. The replay is taken as the
/// connection sends it, so a long one, such as a whole transcript, can be
/// produced an event at a time rather than held in memory at once. It does
/// not count against the backlog, so a long one never drops the client. A
/// subscriber further than `backlog` live events behind is dropped with
/// [`DetachReason::Lagged`] rather than buffered without end.
///
/// The events carry no time or notification; [`subscription_of`] sends them.
///
/// # Panics
///
/// When `backlog` is 0.
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): replay StreamEvents in subscription() and publish them with Publisher::try_publish, removing subscription_of and Publisher::try_publish_event.
pub fn subscription<R>(backlog: usize, replay: R) -> (Publisher, Subscription)
where
    R: IntoIterator<Item = (Seq, SessionEvent)>,
    R::IntoIter: Send + Sync + 'static,
{
    subscription_of(
        backlog,
        replay
            .into_iter()
            .map(|(seq, event)| StreamEvent::new(seq, event)),
    )
}

/// [`subscription`], replaying events with their time and notification.
pub fn subscription_of<R>(backlog: usize, replay: R) -> (Publisher, Subscription)
where
    R: IntoIterator<Item = StreamEvent>,
    R::IntoIter: Send + Sync + 'static,
{
    let (events, receiver) = mpsc::channel(backlog);
    let reason = Arc::new(OnceLock::new());
    let publisher = Publisher {
        events,
        reason: Arc::clone(&reason),
    };
    let subscription = Subscription {
        replay: Replay::Ready(Box::new(replay.into_iter())),
        events: receiver,
        reason,
    };
    (publisher, subscription)
}

/// One event of a session's stream as a subscription carries it: what a
/// [`crate::methods::SESSION_EVENT`] notification sends of it
/// ([`crate::SessionEventEnvelope`]) but the session.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct StreamEvent {
    pub seq: Seq,
    pub event: SessionEvent,
    /// When it happened, in unix milliseconds, if known.
    pub at: Option<u64>,
    /// What the event, a card, is about, when it shows a notification.
    pub notification: Option<Box<NotificationInfo>>,
    /// The saved entry the events before it show the conversation through
    /// ([`crate::SessionEventEnvelope::after_entry`]).
    pub after_entry: Option<EntryId>,
    /// Who wrote the event, a user message, when the person did not
    /// ([`crate::SessionEventEnvelope::origin`]).
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): add origin to SessionEvent::UserMessage and remove SessionEventEnvelope::origin, HistoryEvent::origin and StreamEvent::origin.
    pub origin: Option<MessageOrigin>,
    /// What the person replied or reacted to, for a user message.
    pub about: Option<Box<crate::PromptAbout>>,
}

/// The event as a [`crate::methods::SESSION_HISTORY`] page carries it:
/// all of it but its seq, which saved entries have none of.
impl From<StreamEvent> for HistoryEvent {
    fn from(event: StreamEvent) -> Self {
        let StreamEvent {
            seq: _,
            event,
            at,
            notification,
            after_entry,
            origin,
            about,
        } = event;
        let mut page = HistoryEvent::new(event);
        page.at = at;
        page.notification = notification;
        page.after_entry = after_entry;
        page.origin = origin;
        page.about = about;
        page
    }
}

impl StreamEvent {
    /// `event` at `seq`, with no time, notification, entry or origin.
    pub fn new(seq: Seq, event: SessionEvent) -> Self {
        Self {
            seq,
            event,
            at: None,
            notification: None,
            after_entry: None,
            origin: None,
            about: None,
        }
    }
}

/// The daemon's end of one subscription: publishes one session's live events
/// to one attached client. Publish, and replay through [`subscription`],
/// only events that encode as JSON; one with a non-UTF-8 path does not, and
/// its connection would fail on it.
///
/// Dropping it ends the subscription once the client has the events already
/// published, without a [`crate::methods::SESSION_DETACHED`] notification;
/// [`Publisher::close`] ends it with one.
#[derive(Debug)]
pub struct Publisher {
    events: mpsc::Sender<StreamEvent>,
    /// Set once: by the first lag, or by [`Publisher::close`].
    reason: Arc<OnceLock<DetachReason>>,
}

/// Why [`Publisher::try_publish`] did not queue an event. Either way, drop
/// the publisher: the subscription takes no more events.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Published {
    /// The subscription's backlog is full. The publisher has closed it with
    /// [`DetachReason::Lagged`], so the client gets the events it already
    /// has queued, then a detached notification, once the publisher drops.
    #[error("the subscriber fell a whole backlog behind")]
    Lagged,
    /// The subscription is gone: the client detached, attached again, or
    /// left.
    #[error("the subscriber is gone")]
    Gone,
}

impl Publisher {
    /// Queues one event. Never waits, so a turn never blocks on a client.
    ///
    /// Once it has reported [`Published::Lagged`], it keeps doing so even
    /// after the backlog drains, so the client never sees a gap in `seq`.
    ///
    /// The event carries no time or notification; see
    /// [`Self::try_publish_event`].
    pub fn try_publish(&self, seq: Seq, event: SessionEvent) -> Result<(), Published> {
        self.try_publish_event(StreamEvent::new(seq, event))
    }

    /// [`Self::try_publish`], for an event with its time and notification.
    pub fn try_publish_event(&self, event: StreamEvent) -> Result<(), Published> {
        if self.reason.get().is_some() {
            return Err(Published::Lagged);
        }
        match self.events.try_send(event) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => {
                // Only this publisher sets the reason, and only once.
                let _ = self.reason.set(DetachReason::Lagged);
                Err(Published::Lagged)
            }
            Err(TrySendError::Closed(_)) => Err(Published::Gone),
        }
    }

    /// Resolves once the subscription is gone, as [`Published::Gone`]
    /// reports.
    pub async fn closed(&self) {
        self.events.closed().await;
    }

    /// Whether the subscription is gone, as [`Published::Gone`] reports, so
    /// a publisher whose client left can be dropped before the next event.
    pub fn is_gone(&self) -> bool {
        self.events.is_closed()
    }

    /// Ends the subscription with `reason`, such as
    /// [`DetachReason::DaemonStopping`]: the client gets the events already
    /// published, then a detached notification. A subscription that already
    /// lagged keeps [`DetachReason::Lagged`].
    pub fn close(self, reason: DetachReason) {
        let _ = self.reason.set(reason);
    }
}

/// The connection's end of one subscription. [`crate::serve_connection`]
/// forwards its events, then its detach reason, if any.
pub struct Subscription {
    /// Sent before any live event.
    replay: Replay,
    events: mpsc::Receiver<StreamEvent>,
    reason: Arc<OnceLock<DetachReason>>,
}

type ReplayEvents = Box<dyn Iterator<Item = StreamEvent> + Send + Sync>;

/// A flush can interrupt `next`. Keep the outstanding read in the subscription
/// so the drain picks up that exact event, not the one after it.
enum Replay {
    Ready(ReplayEvents),
    Reading {
        ready: mpsc::Receiver<Box<StreamEvent>>,
        worker: tokio::task::JoinHandle<Option<(ReplayEvents, Box<StreamEvent>)>>,
    },
    Done,
}

impl Replay {
    async fn next(&mut self) -> Option<Box<StreamEvent>> {
        // A saved replay may read disk and render tool results. Admit one
        // renderer per available CPU; never hold a worker while sending.
        static RENDERERS: OnceLock<tokio::sync::Semaphore> = OnceLock::new();
        if matches!(self, Self::Ready(_)) {
            let renderers = RENDERERS.get_or_init(|| {
                tokio::sync::Semaphore::new(
                    std::thread::available_parallelism().map_or(1, usize::from),
                )
            });
            let permit = renderers
                .acquire()
                .await
                .expect("replay semaphore stays open");
            let Self::Ready(mut events) = std::mem::replace(self, Self::Done) else {
                unreachable!()
            };
            // One event ready and one being rendered. Keep the same worker
            // while the client keeps up, but never park it on a slow socket.
            let (send, ready) = mpsc::channel(1);
            let worker = tokio::task::spawn_blocking(move || {
                let _permit = permit;
                while !send.is_closed() {
                    let event = events.next()?;
                    match send.try_send(Box::new(event)) {
                        Ok(()) => (),
                        Err(TrySendError::Full(event)) => return Some((events, event)),
                        Err(TrySendError::Closed(_)) => break,
                    }
                }
                None
            });
            *self = Self::Reading { ready, worker };
        }
        let Self::Reading { ready, worker } = self else {
            return None;
        };
        if let Some(event) = ready.recv().await {
            return Some(event);
        }
        match worker.await.expect("session replay failed") {
            Some((events, event)) => {
                *self = Self::Ready(events);
                Some(event)
            }
            None => {
                *self = Self::Done;
                None
            }
        }
    }
}

impl fmt::Debug for Subscription {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Subscription")
            .field("events", &self.events)
            .field("reason", &self.reason)
            .finish_non_exhaustive()
    }
}

impl Subscription {
    /// The next event, replayed ones first, or `None` once the publisher is
    /// gone and every published event was taken.
    pub(crate) async fn next(&mut self) -> Option<StreamEvent> {
        match self.replay.next().await {
            Some(event) => Some(*event),
            None => self.events.recv().await,
        }
    }

    /// Drain replay first, then live events without waiting for a new one.
    pub(crate) async fn drain_next(&mut self) -> Next {
        if let Some(event) = self.replay.next().await {
            return Next::Event(event);
        }
        match self.events.try_recv() {
            Ok(event) => Next::Event(Box::new(event)),
            Err(TryRecvError::Empty) => Next::Empty,
            Err(TryRecvError::Disconnected) => Next::Ended,
        }
    }

    /// Why the publisher ended the subscription, once [`Self::next`] has
    /// returned `None` or [`Self::drain_next`] [`Next::Ended`]; `None` when it
    /// dropped without a reason.
    pub(crate) fn reason(&self) -> Option<DetachReason> {
        self.reason.get().copied()
    }
}

/// What [`Subscription::drain_next`] found.
pub(crate) enum Next {
    /// Boxed: an event is far larger than the other variants.
    Event(Box<StreamEvent>),
    /// Nothing published yet; the publisher may still publish.
    Empty,
    /// The publisher is gone and every event it published was taken.
    Ended,
}

#[cfg(test)]
#[path = "subscription_tests.rs"]
mod tests;
