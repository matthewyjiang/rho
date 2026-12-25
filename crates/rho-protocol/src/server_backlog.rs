//! What waits for one connection's client: the answers it has not read, and
//! its requests not answered yet. While too much does, the connection's
//! reader runs no more requests ([`Backlog::room`]), so a client that does
//! not read slows itself down instead of growing the daemon's memory.
//! Nothing is dropped or reordered, and reading goes on by itself.
//!
//! The limits say when reading stops, not how much can wait at most: every
//! request already taken still finishes and queues its answer.

use std::{fmt, sync::Arc};

use tokio::sync::watch;

/// How many bytes of answers may wait for a client before its connection
/// reads no more requests. It holds up requests, never an answer, so
/// one of any size goes. Events are bounded on their own
/// ([`crate::forward::NOTIFICATION_QUEUE`]) and do not count, so they never
/// hold up a request, such as a cancel.
//
// A tripwire: four of the largest messages there are (`MAX_LINE_BYTES`,
// 16 MiB). Over 7 minutes of a daemon in daily use, 12 connections, sampled
// every 20 ms, no client left more than 234 KB unread, a full socket buffer.
pub(crate) const UNREAD_ANSWERS_BYTES: usize = 4 * crate::MAX_LINE_BYTES;

/// How many requests may be under way before the connection reads no more:
/// the byte limit cannot stop a burst, all of which is read before its first
/// answer exists. Requests that stay open by design do not count
/// ([`crate::server_answers`]), since the client may have to send another to
/// end one.
//
// A tripwire, chosen rather than measured: what counts is answered from this
// machine's files and memory, so a burst past it only waits for its own
// first answers.
pub(crate) const UNANSWERED_REQUESTS: usize = 256;

/// What waits for one connection's client.
#[derive(Clone)]
pub(crate) struct Backlog(Arc<watch::Sender<Waiting>>);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Waiting {
    unread_bytes: usize,
    unanswered: usize,
}

/// A limit a connection's [`Backlog`] is at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Full {
    UnreadAnswers { bytes: usize },
    UnansweredRequests { requests: usize },
}

impl fmt::Display for Full {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnreadAnswers { bytes } => write!(
                formatter,
                "{bytes} bytes of answers wait to be read \
                 (UNREAD_ANSWERS_BYTES is {UNREAD_ANSWERS_BYTES})"
            ),
            Self::UnansweredRequests { requests } => write!(
                formatter,
                "{requests} requests wait for an answer \
                 (UNANSWERED_REQUESTS is {UNANSWERED_REQUESTS})"
            ),
        }
    }
}

impl Waiting {
    fn full(self) -> Option<Full> {
        if self.unread_bytes >= UNREAD_ANSWERS_BYTES {
            Some(Full::UnreadAnswers {
                bytes: self.unread_bytes,
            })
        } else if self.unanswered >= UNANSWERED_REQUESTS {
            Some(Full::UnansweredRequests {
                requests: self.unanswered,
            })
        } else {
            None
        }
    }
}

impl Backlog {
    pub(crate) fn new() -> Self {
        Self(Arc::new(watch::Sender::new(Waiting::default())))
    }

    /// Counts `bytes` of an answer as unread until the returned guard drops,
    /// once it is written.
    pub(crate) fn unread(&self, bytes: usize) -> Unread {
        self.0.send_modify(|waiting| waiting.unread_bytes += bytes);
        Unread {
            backlog: self.clone(),
            bytes,
        }
    }

    /// Counts a request as unanswered until the returned guard drops.
    pub(crate) fn count_request(&self) -> Counted {
        self.0.send_modify(|waiting| waiting.unanswered += 1);
        Counted(self.clone())
    }

    /// The limit it is at, if any.
    pub(crate) fn full(&self) -> Option<Full> {
        self.0.borrow().full()
    }

    /// Resolves once it is at no limit.
    pub(crate) async fn room(&self) {
        let mut waiting = self.0.subscribe();
        // Never fails: `self` holds the sender.
        let _ = waiting.wait_for(|waiting| waiting.full().is_none()).await;
    }
}

/// An answer the client has not read.
pub(crate) struct Unread {
    backlog: Backlog,
    bytes: usize,
}

impl Drop for Unread {
    fn drop(&mut self) {
        let bytes = self.bytes;
        self.backlog
            .0
            .send_modify(|waiting| waiting.unread_bytes -= bytes);
    }
}

/// A request that counts toward [`UNANSWERED_REQUESTS`].
pub(crate) struct Counted(Backlog);

impl Drop for Counted {
    fn drop(&mut self) {
        self.0 .0.send_modify(|waiting| waiting.unanswered -= 1);
    }
}
