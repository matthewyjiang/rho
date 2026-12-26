//! The connection's outgoing queue, the one writer that drains it, and the
//! duty to answer each request handed to the service through it.

use tokio::{
    io::AsyncWrite,
    sync::{mpsc, watch, OwnedSemaphorePermit},
};

use crate::forward::notification;
use crate::jsonrpc::{CompressionContext, JSONRPC_VERSION};
use crate::methods::{DaemonStoppingNotification, DaemonStoppingParams};
use crate::server_answers::Answers;
use crate::server_backlog::{Backlog, Counted, Unread};
use crate::server_codec::Encoded;
use crate::server_compression::{notification_context, Compressing};
use crate::server_connection::CLOSE_GRACE;
use crate::server_in_flight::Unanswered;
use crate::{
    jsonrpc, DaemonEnding, FrameError, Message, MessageWriter, RequestId, Response, RpcError,
};

/// Messages queued for the connection's writer, written in queue order.
///
/// Responses wait here however many there are, encoded, and count in the
/// connection's [`Backlog`] until written: while too much waits there, the
/// connection reads no more requests, and only those it already took add to
/// it. A request's answer never waits behind events.
///
/// Notifications are bounded: each holds one of the connection's
/// [`crate::forward::NOTIFICATION_QUEUE`] permits until written, so a client
/// that stops reading stalls its forwarders, and their publishers report
/// the lag, instead of growing this queue. One queue for both keeps write
/// order equal to queue order, which the forwarders' ordering rests on.
#[derive(Clone)]
pub(crate) struct Outbox {
    queue: mpsc::UnboundedSender<Outgoing>,
    pub(crate) backlog: Backlog,
}

/// The answer to one request, its result already text.
pub(crate) struct Reply {
    /// As [`Response::id`].
    pub(crate) id: Option<RequestId>,
    pub(crate) outcome: Result<Encoded, RpcError>,
}

impl Reply {
    /// The reply as its line, without the newline, as
    /// [`Message::into_line`] writes a [`Response`].
    fn into_line(self) -> Vec<u8> {
        let Self { id, outcome } = self;
        match outcome {
            // Around the result in its own buffer: a second one of the same
            // size is a fresh mapping for a long answer.
            Ok(Encoded(mut line)) => {
                let id = serde_json::to_string(&id).expect("a request id always serializes");
                line.insert_str(
                    0,
                    &format!(r#"{{"jsonrpc":"{JSONRPC_VERSION}","id":{id},"result":"#),
                );
                line.push('}');
                line.into_bytes()
            }
            Err(error) => Message::Response(Response {
                id,
                outcome: Err(error),
            })
            .into_line(),
        }
    }
}

/// The connection's writer is gone.
#[derive(Debug)]
pub(crate) struct WriterGone;

impl Outbox {
    /// A connection's queue, and what its writer takes from it.
    pub(crate) fn new() -> (Self, mpsc::UnboundedReceiver<Outgoing>) {
        let (queue, inbox) = mpsc::unbounded_channel();
        let backlog = Backlog::new();
        (Self { queue, backlog }, inbox)
    }

    pub(crate) fn send(&self, outgoing: Outgoing) -> Result<(), WriterGone> {
        self.queue.send(outgoing).map_err(|_| WriterGone)
    }

    /// Queues `reply`, which shares compression context with the rest of
    /// the stream or not.
    pub(crate) fn respond(
        &self,
        reply: Reply,
        context: CompressionContext,
    ) -> Result<(), WriterGone> {
        self.send(Outgoing::Response(self.answer(reply, context)))
    }

    /// [`Self::respond`], discarded once the connection closes; `credits`
    /// are the producer's until it is written.
    pub(crate) fn respond_while_connected(
        &self,
        reply: Reply,
        context: CompressionContext,
        credits: Vec<OwnedSemaphorePermit>,
    ) -> Result<(), WriterGone> {
        self.send(Outgoing::WhileConnected(
            self.answer(reply, context),
            credits,
        ))
    }

    /// Encoded here rather than by the writer: decoded, a small answer takes
    /// over ten times the memory while it waits.
    fn answer(&self, reply: Reply, context: CompressionContext) -> Answer {
        let mut line = reply.into_line();
        line.shrink_to_fit();
        let unread = self
            .backlog
            .unread(line.len() + std::mem::size_of::<Outgoing>());
        Answer {
            line,
            context,
            unread,
        }
    }

    /// Resolves once the writer is gone.
    pub(crate) async fn closed(&self) {
        self.queue.closed().await;
    }
}

/// An encoded response, counted as unread until it is written.
pub(crate) struct Answer {
    pub(crate) line: Vec<u8>,
    context: CompressionContext,
    unread: Unread,
}

/// One message for the connection's writer.
pub(crate) enum Outgoing {
    Response(Answer),
    /// Discard on shutdown; retain the producer's credits until written.
    WhileConnected(Answer, Vec<OwnedSemaphorePermit>),
    /// Holds its queue permit until written.
    Notification(jsonrpc::Notification, OwnedSemaphorePermit),
    /// [`crate::methods::DAEMON_STOPPING`] with this ending, which a
    /// connection queues at most once, after its forwarders ended, so it
    /// cannot grow the queue and needs no permit to bound it.
    Stopping(DaemonEnding),
    /// The answer to the connection's hello, after which everything is
    /// compressed when it holds a slot to.
    Hello {
        answer: Reply,
        compressing: Option<Compressing>,
    },
}

/// The duty to answer one request handed to the service.
///
/// A call that ends without answering, because its handler panicked or the
/// connection abandoned it, answers with an error that says which on drop,
/// so the peer never waits on a request that will not finish.
pub(crate) struct Responder {
    /// `None` once answered.
    id: Option<RequestId>,
    pub(crate) outbox: Outbox,
    /// Whether the answer shares compression context with the rest.
    context: CompressionContext,
    delivery: Delivery,
    /// Dropped with the responder, once the answer is queued.
    unanswered: Unanswered,
    /// Set when the request counts toward the connection's limit
    /// ([`Self::counted`]); dropped once its answer is queued.
    counted: Option<Counted>,
}

enum Delivery {
    Drain,
    WhileConnected(Vec<OwnedSemaphorePermit>),
}

impl Responder {
    pub(crate) fn new(
        id: RequestId,
        outbox: &Outbox,
        context: CompressionContext,
        unanswered: Unanswered,
    ) -> Self {
        Self {
            id: Some(id),
            outbox: outbox.clone(),
            context,
            delivery: Delivery::Drain,
            unanswered,
            counted: None,
        }
    }

    /// Counts the request toward those the connection takes at once, if it
    /// `answers` promptly.
    pub(crate) fn counted(mut self, answers: Answers) -> Self {
        self.counted = match answers {
            Answers::Promptly => Some(self.outbox.backlog.count_request()),
            Answers::Eventually => None,
        };
        self
    }

    pub(crate) fn while_connected(mut self, permit: OwnedSemaphorePermit) -> Self {
        match &mut self.delivery {
            Delivery::Drain => self.delivery = Delivery::WhileConnected(vec![permit]),
            Delivery::WhileConnected(credits) => credits.push(permit),
        }
        self
    }

    pub(crate) fn send(mut self, outcome: Result<Encoded, RpcError>) {
        self.answer(outcome);
    }

    fn answer(&mut self, outcome: Result<Encoded, RpcError>) {
        if let Some(id) = self.id.take() {
            // Fails only once the writer is gone; then nobody can hear it.
            let reply = Reply {
                id: Some(id),
                outcome,
            };
            let _ = match &mut self.delivery {
                Delivery::Drain => self.outbox.respond(reply, self.context),
                Delivery::WhileConnected(credits) => self.outbox.respond_while_connected(
                    reply,
                    self.context,
                    std::mem::take(credits),
                ),
            };
            // After the answer counts as unread, so the reader never sees
            // the request count as neither.
            self.counted = None;
        }
    }
}

impl Drop for Responder {
    fn drop(&mut self) {
        self.answer(Err(self.unanswered.why()));
    }
}

/// Writes queued messages in order until every sender is gone or a write
/// fails, or, once `closing` is set, a write does not finish within
/// [`CLOSE_GRACE`]. Returning drops `inbox`, which tells the reader to stop.
pub(crate) async fn write_messages<W: AsyncWrite + Unpin>(
    mut writer: MessageWriter<W>,
    mut inbox: mpsc::UnboundedReceiver<Outgoing>,
    closing: watch::Receiver<bool>,
) -> Result<(), FrameError> {
    // The connection's compression slot, held while it compresses.
    let mut _compressed = None;
    while let Some(outgoing) = inbox.recv().await {
        // The permit returns to the queue once the line is written.
        let mut _permit = None;
        let _credits;
        // Unread until the line is written.
        let _unread;
        let mut compressing = None;
        let (line, context) = match outgoing {
            Outgoing::Hello {
                answer,
                compressing: slot,
            } => {
                compressing = slot;
                (answer.into_line(), CompressionContext::Shared)
            }
            Outgoing::Response(answer) => {
                _unread = answer.unread;
                (answer.line, answer.context)
            }
            Outgoing::WhileConnected(answer, credits) => {
                if *closing.borrow() {
                    continue;
                }
                _credits = credits;
                _unread = answer.unread;
                (answer.line, answer.context)
            }
            Outgoing::Notification(notification, permit) => {
                _permit = Some(permit);
                let context = notification_context(&notification.method);
                (Message::Notification(notification).into_line(), context)
            }
            Outgoing::Stopping(ending) => {
                let params = DaemonStoppingParams::new(ending);
                let notice = notification::<DaemonStoppingNotification>(&params)
                    .expect("a stopping notice holds only JSON data");
                (
                    Message::Notification(notice).into_line(),
                    CompressionContext::Shared,
                )
            }
        };
        let mut closing = closing.clone();
        let stalled = async {
            // The sender outlives the writer, so this only waits.
            let _ = closing.wait_for(|closing| *closing).await;
            tokio::time::sleep(CLOSE_GRACE).await;
        };
        tokio::select! {
            written = writer.write_line(line, context) => written?,
            () = stalled => return Err(FrameError::Stalled { grace: CLOSE_GRACE }),
        }
        // What follows the hello answer's line is compressed.
        if let Some(slot) = compressing {
            writer.compress()?;
            _compressed = Some(slot);
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "server_outbox_tests.rs"]
mod tests;
