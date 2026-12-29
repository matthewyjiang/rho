//! Serving one connection: the reader and the single writer run side by
//! side until the peer leaves or the daemon shuts down, then the calls
//! already read finish, save those that only read and take too long at a
//! shutdown, and the connection closes within [`CLOSE_GRACE`].

use std::{
    convert::Infallible,
    future::Future,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
    time::Duration,
};

use tokio::{
    io::{AsyncRead, AsyncWrite},
    sync::watch,
};

use crate::{
    forward::Forwarders,
    server_host::HostService as _,
    server_in_flight::Calls,
    server_outbox::{self, Outbox, Outgoing},
    server_read::{read_requests, Stopped},
    DaemonInfo, FrameError, MessageReader, MessageWriter, Service,
};

/// One connection [`serve_connection`] serves, distinct from every other
/// in the process, so a service can tell which connection a call came from
/// and know when that connection leaves ([`Service::left_connection`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ConnectionId(u64);

impl ConnectionId {
    /// A connection numbered `id`, for a service's own tests: only
    /// [`serve_connection`] numbers the connections it serves.
    pub const fn new(id: u64) -> Self {
        Self(id)
    }

    /// The next connection's id.
    pub(crate) fn next() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

/// How long a closing connection waits for its peer to take each message
/// before it gives up on the rest, so a client that stopped reading, such as
/// a suspended TUI, cannot hold the daemon's stop open.
//
// Measured: a client reading a Unix socket decoded 16 MiB of session event
// lines, as much as a session's whole replay buffer, in 92 ms; one line, at
// most `MAX_LINE_BYTES`, takes no longer. So this trips only on a peer that
// is not reading, and still leaves the stop most of its turn drain budget.
pub const CLOSE_GRACE: Duration = Duration::from_secs(1);

/// Serves one connection until the peer stops sending or `shutdown`
/// resolves.
///
/// Requests are read in order, and `rho/hello` is answered before the next
/// line is read, so nothing reaches `service` until the handshake succeeds.
/// A hello that names another build than `info`'s is accepted with a
/// [`crate::HelloResponse::skew`], whose cost comes from [`Service::skewed`].
/// After it, each service request runs in its own task and is answered when
/// it completes: a slow request does not hold up later ones, and responses
/// may arrive out of order, paired with their requests by id. Every outgoing
/// message goes through one writer, so frames never interleave.
///
/// While 64 MiB of answers wait for the peer to read them, or 256 of its
/// requests for an answer that needs only this machine, the connection reads
/// no more requests, and goes on by itself once fewer do. Nothing is dropped,
/// and events are sent meanwhile. So a peer keeps reading while it sends.
///
/// Requests also *run* concurrently, so a client that needs one request to
/// take effect before another sends the second only after the first's
/// response arrives. The exception is the prompts, changes, and rewinds of a
/// session, which take it in the order they were read when the service lines
/// them up ([`Service::session_order`]).
///
/// `rho/auth/login` likewise answers, then forwards the login's prompt and
/// end as `rho/auth/login_prompt` and `rho/auth/login_finished`; the
/// connection's end drops the login's stream, which tells the login its
/// client left.
///
/// `rho/session/attach` and `rho/session/observe` answer, then forward the
/// session's events as `rho/session/event` notifications, and
/// `rho/session/detached` when the publisher closes with a reason. Attaching
/// or observing a session again replaces its forwarder; `rho/session/detach`,
/// which has no [`Service`] method, stops it by dropping that session's
/// [`crate::Subscription`], which the publisher sees as
/// [`crate::Published::Gone`]. Events a forwarder queued come before the
/// response that replaced or stopped it, and none come after.
///
/// When the peer stops sending, a write fails, or `shutdown` resolves, the
/// connection stops reading, lets the requests it has already read run to
/// completion, writes the responses it still can, and closes. One that only
/// reads is dropped once the peer is gone and nobody can hear it. Once
/// `shutdown` resolved, also on a connection that stopped reading before,
/// a request that only reads has one more second: one still running then is
/// dropped where it waits and answered [`crate::ErrorCode::DaemonStopping`],
/// so a slow read cannot hold the daemon's stop or restart. A request that
/// may change something is never dropped, however long it takes. The service
/// hears which requests either was ([`crate::HostService::closing_slowly`]).
/// Finishing the requests already read is how
/// the `rho/daemon/stop` acknowledgement reaches the client although the
/// stop itself resolves `shutdown`. Its forwarders send what their
/// publishers have already published, and the reason of each publisher
/// already closed, then end; they never wait for more, so a service that
/// closes its publishers before `shutdown` resolves tells every attached
/// client why it was detached. Once they ended, a connection that
/// `shutdown` closes, whose hello was accepted, sends `rho/daemon/stopping`
/// with the service's [`Service::ending`], if it has one, after them and
/// before only the responses still to come. Once it is closing, each write
/// must finish within [`CLOSE_GRACE`]; a peer that stops reading loses the
/// rest, and the connection ends with [`FrameError::Stalled`].
///
/// Recoverable protocol errors (bad JSON, invalid messages, unknown methods)
/// get an error response and the connection continues; framing errors end it
/// once the requests already read are answered.
///
/// # Panics
///
/// Outside a Tokio runtime, because each request runs in a spawned task.
pub async fn serve_connection<S, Svc>(
    stream: S,
    info: &DaemonInfo,
    service: Arc<Svc>,
    shutdown: impl Future<Output = ()>,
) -> Result<(), FrameError>
where
    S: AsyncRead + AsyncWrite,
    Svc: Service + 'static,
{
    let (reader, writer) = tokio::io::split(stream);
    let (outbox, inbox) = Outbox::new();
    let mut calls = Calls::default();
    let in_flight = Arc::clone(&calls.in_flight);
    let forwarders = Arc::new(Forwarders::new());
    let closing = watch::Sender::new(false);
    let left = watch::Sender::new(false);
    let shut_down = watch::Sender::new(false);
    let mut shutting_down = shut_down.subscribe();
    let host = Arc::clone(&service);
    // Ends with the connection, also one that stopped reading before the
    // daemon shut down and still waits for its calls.
    let slow_reads = async {
        shutdown.await;
        shut_down.send_replace(true);
        if let Some(slow) = in_flight.abandon_slow_reads().await {
            host.host().closing_slowly(slow);
        }
        std::future::pending::<Infallible>().await
    };
    let serve = async {
        // The writer ends once every sender is gone (the reader's once its
        // forwarders ended, each forwarder's when the reader stops them, and
        // each call's when that call has answered) or a write fails.
        let (read, write) = tokio::join!(
            async {
                let read = read_requests(
                    MessageReader::new(reader),
                    info,
                    Arc::clone(&service),
                    &outbox,
                    async {
                        // Its sender outlives the reader.
                        let _ = shutting_down.wait_for(|shut_down| *shut_down).await;
                    },
                    &mut calls,
                    &forwarders,
                )
                .await;
                closing.send_replace(true);
                // Not at a shutdown, whose client may still send.
                left.send_replace(matches!(read, Ok(Stopped::Left) | Err(FrameError::Io(_))));
                // Unlike calls, forwarders end with the connection. A
                // forwarder waiting for queue room is freed once the writer
                // gives up, which drops the queued messages and their
                // permits.
                forwarders.end_all().await;
                // After every notification the forwarders queued, such as
                // each session's detach reason. A send fails only once the
                // writer gave up; then nobody can hear it.
                if let Ok(Stopped::Shutdown { accepted: true }) = read {
                    if let Some(ending) = service.ending() {
                        let _ = outbox.send(Outgoing::Stopping(ending));
                    }
                }
                drop(outbox);
                read.map(drop)
            },
            server_outbox::write_messages(
                MessageWriter::new(writer),
                inbox,
                closing.subscribe(),
                left.subscribe(),
            ),
        );
        // After a failed write, calls may still be running; their answers go
        // nowhere, but they finish, or are abandoned.
        while calls.tasks.join_next().await.is_some() {}
        if let Some(waited) = calls.in_flight.take_waited() {
            // By method alone, never a request's params.
            tracing::warn!(
                calls = ?waited.calls,
                "answered the requests a stop waited for: how many, and when the last was"
            );
        }
        read.and(write)
    };
    tokio::select! {
        biased;
        // First, so the reader sees the shutdown before it reads on.
        never = slow_reads => match never {},
        served = serve => served,
    }
}
