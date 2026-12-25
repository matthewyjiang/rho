//! The connection's outgoing queue, the one writer that drains it, and the
//! duty to answer each request handed to the service through it.

use serde_json::Value;
use tokio::{
    io::AsyncWrite,
    sync::{mpsc, watch, OwnedSemaphorePermit},
};

use crate::forward::notification;
use crate::jsonrpc::CompressionContext;
use crate::methods::{DaemonStoppingNotification, DaemonStoppingParams};
use crate::server_compression::{notification_context, Compressing};
use crate::server_connection::CLOSE_GRACE;
use crate::server_in_flight::Unanswered;
use crate::{
    jsonrpc, DaemonEnding, FrameError, Message, MessageWriter, RequestId, Response, RpcError,
};

/// Messages queued for the connection's writer, written in queue order.
///
/// Responses are unbounded: each answers a request the peer sent, so they
/// grow only while the peer sends requests faster than it reads the answers.
/// Only the daemon's user reaches the socket, directly or through the
/// WebSocket bridge with their token, so only a buggy frontend does that,
/// and it costs memory rather than correctness. Host stream reads answer
/// at most 1 MiB each, one waiting per stream. A request's answer
/// never waits behind events.
///
/// Notifications are bounded: each holds one of the connection's
/// [`crate::forward::NOTIFICATION_QUEUE`] permits until written, so a client
/// that stops reading stalls its forwarders, and their publishers report
/// the lag, instead of growing this queue. One queue for both keeps write
/// order equal to queue order, which the forwarders' ordering rests on.
pub(crate) type Outbox = mpsc::UnboundedSender<Outgoing>;

/// One message for the connection's writer.
pub(crate) enum Outgoing {
    /// A response, which shares compression context with the rest of the
    /// stream or not.
    Response(Response, CompressionContext),
    /// Discard on shutdown; retain the producer's credits until written.
    WhileConnected(Response, CompressionContext, Vec<OwnedSemaphorePermit>),
    /// Holds its queue permit until written.
    Notification(jsonrpc::Notification, OwnedSemaphorePermit),
    /// [`crate::methods::DAEMON_STOPPING`] with this ending, which a
    /// connection queues at most once, after its forwarders ended, so it
    /// cannot grow the queue and needs no permit to bound it.
    Stopping(DaemonEnding),
    /// The answer to the connection's hello, after which everything is
    /// compressed when it holds a slot to.
    Hello {
        answer: Response,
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
        }
    }

    pub(crate) fn while_connected(mut self, permit: OwnedSemaphorePermit) -> Self {
        match &mut self.delivery {
            Delivery::Drain => self.delivery = Delivery::WhileConnected(vec![permit]),
            Delivery::WhileConnected(credits) => credits.push(permit),
        }
        self
    }

    pub(crate) fn send(mut self, outcome: Result<Value, RpcError>) {
        self.answer(outcome);
    }

    fn answer(&mut self, outcome: Result<Value, RpcError>) {
        if let Some(id) = self.id.take() {
            // Fails only once the writer is gone; then nobody can hear it.
            let response = Response {
                id: Some(id),
                outcome,
            };
            let outgoing = match &mut self.delivery {
                Delivery::Drain => Outgoing::Response(response, self.context),
                Delivery::WhileConnected(credits) => {
                    Outgoing::WhileConnected(response, self.context, std::mem::take(credits))
                }
            };
            let _ = self.outbox.send(outgoing);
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
        let mut compressing = None;
        let (message, context) = match outgoing {
            Outgoing::Hello {
                answer,
                compressing: slot,
            } => {
                compressing = slot;
                (Message::Response(answer), CompressionContext::Shared)
            }
            Outgoing::Response(response, context) => (Message::Response(response), context),
            Outgoing::WhileConnected(response, context, credits) => {
                if *closing.borrow() {
                    continue;
                }
                _credits = credits;
                (Message::Response(response), context)
            }
            Outgoing::Notification(notification, permit) => {
                _permit = Some(permit);
                let context = notification_context(&notification.method);
                (Message::Notification(notification), context)
            }
            Outgoing::Stopping(ending) => {
                let params = DaemonStoppingParams::new(ending);
                let notice = notification::<DaemonStoppingNotification>(&params)
                    .expect("a stopping notice holds only JSON data");
                (Message::Notification(notice), CompressionContext::Shared)
            }
        };
        let mut closing = closing.clone();
        let stalled = async {
            // The sender outlives the writer, so this only waits.
            let _ = closing.wait_for(|closing| *closing).await;
            tokio::time::sleep(CLOSE_GRACE).await;
        };
        tokio::select! {
            written = writer.write_in(&message, context) => written?,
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
