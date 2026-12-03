//! The connection's outgoing queue, the one writer that drains it, and the
//! duty to answer each request handed to the service through it.

use serde_json::Value;
use tokio::{
    io::AsyncWrite,
    sync::{mpsc, watch, OwnedSemaphorePermit},
};

use crate::forward::notification;
use crate::methods::{DaemonStoppingNotification, DaemonStoppingParams};
use crate::server_connection::CLOSE_GRACE;
use crate::{
    jsonrpc, DaemonEnding, ErrorCode, FrameError, Message, MessageWriter, RequestId, Response,
    RpcError,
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
    Response(Response),
    /// Holds its queue permit until written.
    Notification(jsonrpc::Notification, OwnedSemaphorePermit),
    /// [`crate::methods::DAEMON_STOPPING`] with this ending, which a
    /// connection queues at most once, after its forwarders ended, so it
    /// cannot grow the queue and needs no permit to bound it.
    Stopping(DaemonEnding),
}

/// The duty to answer one request handed to the service.
///
/// A call that ends without answering, because its handler panicked or the
/// connection cancelled it, answers with an internal error on drop, so the
/// peer never waits on a request that will not finish.
pub(crate) struct Responder {
    /// `None` once answered.
    id: Option<RequestId>,
    pub(crate) outbox: Outbox,
}

impl Responder {
    pub(crate) fn new(id: RequestId, outbox: &Outbox) -> Self {
        Self {
            id: Some(id),
            outbox: outbox.clone(),
        }
    }

    pub(crate) fn send(mut self, outcome: Result<Value, RpcError>) {
        self.answer(outcome);
    }

    fn answer(&mut self, outcome: Result<Value, RpcError>) {
        if let Some(id) = self.id.take() {
            // Fails only once the writer is gone; then nobody can hear it.
            let _ = self.outbox.send(Outgoing::Response(Response {
                id: Some(id),
                outcome,
            }));
        }
    }
}

impl Drop for Responder {
    fn drop(&mut self) {
        self.answer(Err(RpcError::new(
            ErrorCode::InternalError,
            "the daemon failed while handling this request",
        )));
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
    while let Some(outgoing) = inbox.recv().await {
        // The permit returns to the queue once the line is written.
        let (message, _permit) = match outgoing {
            Outgoing::Response(response) => (Message::Response(response), None),
            Outgoing::Notification(notification, permit) => {
                (Message::Notification(notification), Some(permit))
            }
            Outgoing::Stopping(ending) => {
                let params = DaemonStoppingParams::new(ending);
                let notice = notification::<DaemonStoppingNotification>(&params)
                    .expect("a stopping notice holds only JSON data");
                (Message::Notification(notice), None)
            }
        };
        let mut closing = closing.clone();
        let stalled = async {
            // The sender outlives the writer, so this only waits.
            let _ = closing.wait_for(|closing| *closing).await;
            tokio::time::sleep(CLOSE_GRACE).await;
        };
        tokio::select! {
            written = writer.write(&message) => written?,
            () = stalled => return Err(FrameError::Stalled { grace: CLOSE_GRACE }),
        }
    }
    Ok(())
}
