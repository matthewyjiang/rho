//! WebSocket ↔ local daemon NDJSON relay for `rho daemon serve --http`.
//!
//! Wire contract over WebSocket:
//! - Every WebSocket **text frame** carries one complete JSON-RPC 2.0 object
//!   (no trailing newline required; compact JSON emitted toward the client).
//! - Maximum message/frame size matches [`rho_protocol::MAX_LINE_BYTES`]
//!   (16 MiB); a larger message closes with `Size` (1009).
//! - Binary frames from the client are refused with Close code
//!   `Unsupported` (1003).
//! - Once the daemon answers a `rho/hello` naming a codec, which it does only
//!   for a hello that offered one, everything it sends after that answer
//!   reaches the client as
//!   **binary frames**: its compressed stream, split wherever a read ends.
//!   The client joins the payloads back into the stream. The daemon keeps
//!   its cap on compressed connections and its separate frames for
//!   messages that may carry secrets; the bridge never decodes the stream.
//! - A single incoming text frame is compacted to a single line before reaching
//!   the local daemon socket so pretty-printed JSON works cleanly and malformed
//!   input containing raw newlines can never smuggle a second JSON-RPC line.
//! - For the protocol methods that accept a `ClientEnvironment`, the bridge
//!   overlays the client's variables on top of the server host's environment
//!   (captured when the server starts), so remote clients on another OS can
//!   send `{}` or omit `environment` and still get the host's `PATH`/`HOME`.
//!
//! Closing has one owner: the relay decides the close frame once, after the
//! daemon has answered what it already read when that matters, and the writer
//! sends it last.

use std::{
    borrow::Cow,
    collections::VecDeque,
    future::Future,
    io,
    pin::Pin,
    sync::{Mutex, PoisonError},
    task::{Context, Poll},
    time::Duration,
};

use bytes::{BufMut, BytesMut};
use futures_util::{
    stream::{SplitSink, SplitStream},
    SinkExt, StreamExt,
};
use rho_protocol::{
    methods::{
        AGENTS_FILE_DELETE, AGENTS_FILE_GET, AGENTS_FILE_SET, AGENTS_LIST, AGENTS_MODEL_SET,
        AUTH_CHOOSE_STORE, AUTH_CLIPROXYAPI_GET, AUTH_CLIPROXYAPI_SET, AUTH_KEY, AUTH_LIST,
        AUTH_LOGIN, AUTH_LOGOUT, HELLO, HOOKS_LIST, MCP_LIST, MCP_LOGIN, MCP_PROBE, MODEL_LIST,
        MODEL_REFRESH, PLUGINS_INSTALL, PLUGINS_LIST, PLUGINS_SET_ENABLED, PLUGINS_UPDATE,
        PROVIDER_LIST, PROVIDER_SETUP, RUNTIME_LIST, RUNTIME_LOGIN, RUNTIME_LOGOUT,
        RUNTIME_SIGN_IN_STATUS, SESSION_ATTACH, SESSION_CONTROL_ACT, SESSION_FORK, SESSION_NEW,
        SESSION_PROMPT, SKILLS_FILE_GET, SKILLS_LIST,
    },
    ClientEnvironment, FrameError, Message, MessageReader, RequestId, Response, MAX_LINE_BYTES,
};
use serde_json::{Map, Value};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf},
    sync::mpsc,
    time::{Instant, Sleep},
};
use tokio_tungstenite::{
    tungstenite::{
        protocol::{
            frame::{coding::CloseCode, CloseFrame},
            Role, WebSocketConfig,
        },
        Error as WsError, Message as WsMessage,
    },
    WebSocketStream,
};

use crate::app::server_log::ServerLog;
use rho_daemon_link::daemon::Opener;
use rho_other_agents::client_variables;
use rho_sessions::{caller_context::SESSION_ID_ENV, workspace::TRUST_PROJECT_HOOKS_ENV};

/// Frames queued toward one WebSocket client before the bridge stops reading
/// the daemon, so a slow client slows its own daemon connection instead of
/// growing bridge memory.
//
// Backpressure, not buffering: the daemon's connection writer queues its own
// output, so this only smooths bursts. 16 frames bound one stalled client at
// 16 × `MAX_LINE_BYTES` in the worst case, where 128 allowed 2 GiB.
const OUTGOING_QUEUE: usize = 16;

/// Most bytes of the daemon's compressed stream one binary frame carries.
//
// A read returns what the daemon flushed, one message or a few, so most
// frames are far smaller. 64 KiB bounds a stalled client's queue at
// 16 × 64 KiB = 1 MiB, where text frames allow 16 × `MAX_LINE_BYTES`, and
// keeps the 2–10 byte frame header under 0.02% of a full frame.
const STREAM_FRAME_BYTES: usize = 64 * 1024;

/// Keepalive ping interval, so reverse proxies and tunnels do not drop idle
/// attached connections.
//
// Half the 60 s idle timeout common proxies default to (nginx
// `proxy_read_timeout`, AWS ALB `idle_timeout`).
const PING_INTERVAL: Duration = Duration::from_secs(30);

/// How long the bridge waits to hear from the client, before treating the
/// connection as dead: any byte it sends (part of a frame, or the pong to a
/// keepalive ping), or room it makes by taking what the bridge sends it.
//
// Silence on a live, lossy link is TCP's retransmission backoff: a pong
// lost k times in a row lands about 2^k - 1 RTOs late (RTO about 1 s at a
// 760 ms RTT). Measured on plane-geo, 2026-12-03 (netem, 760 ms RTT, one
// flow per network namespace, a ping every 30 s and its echo, 60 min):
// the longest silence was 34.0 s over 4 flows at `loss 3.1%`, and 91.6 s
// over 8 at `loss gemodel 0.8% 25% 100% 0%` (one pong 62.3 s late, 6
// losses). 300 s covers 8 losses in a row (about 255 s) after a 30 s ping
// gap; past that, the client should reconnect.
const IDLE_TIMEOUT: Duration = Duration::from_secs(300);

/// The longest a WebSocket that was cut off, as when its token was revoked,
/// goes on delivering what the daemon sends for the requests it already
/// forwarded, before it closes anyway.
//
// What the daemon already has for the connection is delivered within its
// own `CLOSE_GRACE` (1 s, measured: 16 MiB of event lines in 92 ms), which
// it gives each write once the bridge stops sending. Waiting longer would
// only keep a revoked device receiving the output of slow requests.
pub const CUT_OFF_DRAIN: Duration = rho_protocol::CLOSE_GRACE;

/// The longest the close of a WebSocket that was cut off, and what is queued
/// before it, takes to go once [`CUT_OFF_DRAIN`] is over: a client that takes
/// nothing is gone after both.
pub const CUT_OFF_CLOSE: Duration = rho_protocol::CLOSE_GRACE;

/// How long a request the bridge already read may take to reach the daemon
/// once the bridge drains. A daemon that reads takes the largest in a
/// fraction of this ([`CUT_OFF_DRAIN`]'s measurement); one that reads no
/// requests for now would hold the drain, which has 5 s in all.
const DRAIN_WRITE: Duration = rho_protocol::CLOSE_GRACE;

/// Protocol methods whose `params` include `environment: ClientEnvironment`.
/// A test holds this to the protocol schema.
const ENVIRONMENT_METHODS: [&str; 35] = [
    SESSION_NEW,
    SESSION_FORK,
    SESSION_PROMPT,
    SESSION_ATTACH,
    AUTH_LIST,
    AUTH_CLIPROXYAPI_GET,
    AUTH_CLIPROXYAPI_SET,
    AUTH_KEY,
    AUTH_LOGOUT,
    AUTH_LOGIN,
    AUTH_CHOOSE_STORE,
    PROVIDER_LIST,
    PROVIDER_SETUP,
    MODEL_LIST,
    MODEL_REFRESH,
    RUNTIME_LIST,
    RUNTIME_LOGOUT,
    RUNTIME_SIGN_IN_STATUS,
    RUNTIME_LOGIN,
    MCP_LIST,
    MCP_LOGIN,
    MCP_PROBE,
    HOOKS_LIST,
    PLUGINS_LIST,
    PLUGINS_INSTALL,
    PLUGINS_UPDATE,
    PLUGINS_SET_ENABLED,
    AGENTS_LIST,
    AGENTS_MODEL_SET,
    AGENTS_FILE_GET,
    AGENTS_FILE_SET,
    AGENTS_FILE_DELETE,
    SKILLS_LIST,
    SKILLS_FILE_GET,
    // The daemon refuses it from the bridge (`LocalOnly`); listed so the
    // list stays the schema's.
    SESSION_CONTROL_ACT,
];

/// WebSocket configuration sized to match `rho-protocol`'s 16 MiB message cap.
pub(super) fn websocket_config() -> WebSocketConfig {
    WebSocketConfig::default()
        .max_message_size(Some(MAX_LINE_BYTES))
        .max_frame_size(Some(MAX_LINE_BYTES))
}

/// Relays one authenticated WebSocket connection, upgraded on `socket`, to
/// `daemon` until either side closes, the client falls silent for
/// [`IDLE_TIMEOUT`], `draining` resolves, or `cut_off` does. Draining stops
/// reading the client, delivers every answer the daemon still sends for
/// requests it already read, then closes with `Away` so the client
/// reconnects. `cut_off` resolves with a close, as when the connection's
/// token was revoked: the bridge stops reading the client at once, delivers
/// the daemon's answers to what it already read, for at most
/// [`CUT_OFF_DRAIN`], then sends the client that close, for at most
/// [`CUT_OFF_CLOSE`]; one that takes nothing gets only the end.
pub(super) async fn relay_websocket<S, D>(
    socket: S,
    daemon: D,
    relayed: &Relayed<'_>,
    draining: impl Future<Output = ()>,
    cut_off: impl Future<Output = CloseFrame>,
) where
    S: AsyncRead + AsyncWrite + Unpin,
    D: AsyncRead + AsyncWrite + Unpin,
{
    let ws = WebSocketStream::from_raw_socket(
        ClientSocket::new(socket),
        Role::Server,
        Some(websocket_config()),
    )
    .await;
    relay_frames(ws, daemon, relayed, draining, cut_off).await;
}

/// [`relay_websocket`], over a WebSocket already open on either side: the
/// bridge's, upgraded from a client's request, or one this daemon dialed
/// to a linked machine's bridge (`super::peer`). The WebSocket's far end
/// is "the client" here and `daemon` the local end, whichever of the two
/// sends the requests ([`Flow`]).
pub(super) async fn relay_frames<S, D>(
    ws: WebSocketStream<S>,
    daemon: D,
    relayed: &Relayed<'_>,
    draining: impl Future<Output = ()>,
    cut_off: impl Future<Output = CloseFrame>,
) where
    S: AsyncRead + AsyncWrite + Unpin,
    D: AsyncRead + AsyncWrite + Unpin,
{
    let (ws_sink, ws_stream) = ws.split();
    let (daemon_read, daemon_write) = tokio::io::split(daemon);
    let (frames, outgoing) = mpsc::channel::<WsMessage>(OUTGOING_QUEUE);
    let hello = PendingHellos::default();
    let hello = &hello;
    let relay = async move {
        let forward = daemon_to_client(daemon_read, frames.clone(), hello);
        let writer = frames.clone();
        let outbound = async {
            tokio::select! {
                close = forward => close,
                // The writer failed, as a keepalive ping to a client that
                // left does. The daemon may have nothing to send that would
                // tell, and may be reading nothing either.
                () = writer.closed() => client_gone(),
            }
        };
        tokio::pin!(outbound);
        let inbound = client_to_daemon(ws_stream, daemon_write, relayed, hello, draining, cut_off);
        let first = tokio::select! {
            ended = inbound => First::Client(ended),
            close = &mut outbound => First::Daemon(close),
        };
        let cut_off = matches!(first, First::Client(Inbound::CutOff(_)));
        let close = match first {
            First::Client(Inbound::ClientGone) => None,
            First::Client(Inbound::Refused(close)) => Some(close),
            First::Client(Inbound::CutOff(close)) => {
                if tokio::time::timeout(CUT_OFF_DRAIN, &mut outbound)
                    .await
                    .is_err()
                {
                    relayed.log.warn(format_args!(
                        "closing the cut-off WebSocket of {} though the daemon was still answering it after CUT_OFF_DRAIN ({CUT_OFF_DRAIN:?})",
                        relayed.opener
                    ));
                }
                Some(close)
            }
            First::Client(Inbound::Draining) => {
                (&mut outbound).await;
                Some(close_frame(CloseCode::Away, "server going away".to_owned()))
            }
            First::Client(Inbound::DaemonGone) => Some(outbound.await),
            First::Daemon(close) => Some(close),
        };
        let last = async move {
            if let Some(close) = close {
                let _ = frames.send(WsMessage::Close(Some(close))).await;
            }
        };
        if cut_off {
            // One that takes nothing gets no close, only the end.
            let by = Instant::now() + CUT_OFF_CLOSE;
            let _ = tokio::time::timeout_at(by, last).await;
            Ended::CutOff { by }
        } else {
            last.await;
            Ended::Closed
        }
    };
    let writer = write_frames(ws_sink, outgoing);
    tokio::pin!(writer, relay);
    let ended = tokio::select! {
        ended = &mut relay => ended,
        () = &mut writer => {
            relay.await;
            return;
        }
    };
    match ended {
        Ended::Closed => writer.await,
        Ended::CutOff { by } => {
            let _ = tokio::time::timeout_at(by, writer).await;
        }
    }
}

/// How a relay ended, once its last frame is queued.
enum Ended {
    /// The frames already queued are delivered first.
    Closed,
    /// The client was cut off: they have until `by` ([`CUT_OFF_CLOSE`]), so
    /// one that takes nothing does not stay connected.
    CutOff { by: Instant },
}

/// Which direction of the relay ended first.
enum First {
    Client(Inbound),
    Daemon(CloseFrame),
}

/// Why the client-to-daemon direction ended.
enum Inbound {
    /// The client closed or vanished; nothing more can reach it.
    ClientGone,
    /// Close at once with this frame: the client broke the wire contract.
    Refused(CloseFrame),
    /// The connection was cut off, as when its token was revoked: deliver
    /// the daemon's answers to what it already read, then close with this.
    CutOff(CloseFrame),
    /// The server is draining; deliver the daemon's remaining answers first.
    Draining,
    /// The daemon stopped accepting requests; its side decides the close.
    DaemonGone,
}

/// Sends every queued frame, plus keepalive pings, until the queue closes or
/// the client stops accepting frames. Owning `outgoing` means returning
/// early closes the queue, which stops the daemon-to-client direction.
async fn write_frames<S>(
    mut sink: SplitSink<WebSocketStream<S>, WsMessage>,
    mut outgoing: mpsc::Receiver<WsMessage>,
) where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let mut ping = tokio::time::interval_at(Instant::now() + PING_INTERVAL, PING_INTERVAL);
    ping.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        let message = tokio::select! {
            message = outgoing.recv() => match message {
                Some(message) => message,
                None => break,
            },
            _ = ping.tick() => WsMessage::Ping(Default::default()),
        };
        if sink.send(message).await.is_err() {
            return;
        }
    }
    let _ = sink.close().await;
}

/// Which daemon output the relay is in, as far as the `rho/hello`s it
/// forwarded decide it. Both relay directions run in one task, so the lock
/// never waits; it is there for the relay to be `Send`.
#[derive(Default)]
struct PendingHellos(Mutex<DaemonOutput>);

enum DaemonOutput {
    /// Lines, with the ids of the hellos the daemon has not answered yet,
    /// oldest first, as it answers them. An answer naming a codec
    /// switches what follows to the daemon's compressed stream; the daemon
    /// names one only for a hello that offered it.
    Lines(VecDeque<RequestId>),
    /// The compressed stream, which no later hello's answer changes.
    Compressed,
}

impl Default for DaemonOutput {
    fn default() -> Self {
        Self::Lines(VecDeque::new())
    }
}

impl PendingHellos {
    fn forwarded(&self, id: RequestId) {
        match &mut *self.lock() {
            DaemonOutput::Lines(pending) => pending.push_back(id),
            DaemonOutput::Compressed => {}
        }
    }

    /// Whether the daemon's `line` answers the oldest pending hello naming
    /// a codec. Parses a line only while a hello is pending.
    fn switched_by(&self, line: &[u8]) -> bool {
        let mut output = self.lock();
        let DaemonOutput::Lines(pending) = &mut *output else {
            return false;
        };
        let Some(oldest) = pending.front() else {
            return false;
        };
        let Ok(Message::Response(Response {
            id: Some(id),
            outcome,
        })) = Message::parse(line)
        else {
            return false;
        };
        if id != *oldest {
            return false;
        }
        pending.pop_front();
        let switched = outcome.is_ok_and(|result| result.get("compression").is_some());
        if switched {
            *output = DaemonOutput::Compressed;
        }
        switched
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, DaemonOutput> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Forwards client text frames to the daemon, one NDJSON line each, until
/// the client stops, breaks the wire contract, falls silent, `draining`
/// resolves, or `cut_off` does, also while the daemon takes no requests, as
/// when too many answers wait for this client. Shuts the daemon write half on
/// the way out, so the daemon answers what it already read and then closes
/// its side. A request cut half-way by that is no JSON, so the daemon never
/// runs it.
async fn client_to_daemon<S, W>(
    mut stream: SplitStream<WebSocketStream<S>>,
    mut daemon: W,
    relayed: &Relayed<'_>,
    hello: &PendingHellos,
    draining: impl Future<Output = ()>,
    cut_off: impl Future<Output = CloseFrame>,
) -> Inbound
where
    S: AsyncRead + AsyncWrite + Unpin,
    W: AsyncWrite + Unpin,
{
    tokio::pin!(draining);
    tokio::pin!(cut_off);
    let mut drains = false;
    let ended = loop {
        let next = tokio::select! {
            biased;
            close = &mut cut_off => break Inbound::CutOff(close),
            () = &mut draining => break Inbound::Draining,
            next = stream.next() => next,
        };
        let message = match next {
            None => break Inbound::ClientGone,
            Some(Err(WsError::Capacity(error))) => {
                tracing::debug!(target: "rho_coding_agent::app::daemon_http::bridge", %error, "WebSocket client sent an oversized message");
                break Inbound::Refused(too_large("message"));
            }
            // Also how a silent client ends: its socket fails the read.
            Some(Err(error)) => {
                tracing::debug!(target: "rho_coding_agent::app::daemon_http::bridge", %error, "WebSocket read failed");
                break Inbound::ClientGone;
            }
            Some(Ok(message)) => message,
        };
        match message {
            WsMessage::Text(text) => match prepare_daemon_line(text.as_str(), relayed) {
                Ok(line) => {
                    // Before the write: the daemon's answer may be read
                    // while the write still waits.
                    if let Some(id) = line.hello {
                        hello.forwarded(id);
                    }
                    let written = async {
                        daemon.write_all(&line.bytes).await?;
                        daemon.flush().await
                    };
                    let out_of_time = async {
                        (&mut draining).await;
                        drains = true;
                        tokio::time::sleep(DRAIN_WRITE).await;
                    };
                    tokio::select! {
                        biased;
                        close = &mut cut_off => break Inbound::CutOff(close),
                        written = written => if written.is_err() {
                            break Inbound::DaemonGone;
                        },
                        () = out_of_time => break Inbound::Draining,
                    }
                    if drains {
                        break Inbound::Draining;
                    }
                }
                Err(TooLarge { bytes }) => {
                    break Inbound::Refused(too_large(&format!("message of {bytes} bytes")));
                }
            },
            WsMessage::Binary(_) => {
                break Inbound::Refused(close_frame(
                    CloseCode::Unsupported,
                    "rho-protocol requires UTF-8 JSON text frames".to_owned(),
                ));
            }
            WsMessage::Close(_) => break Inbound::ClientGone,
            // tungstenite answers pings itself; `ClientSocket` saw the bytes.
            WsMessage::Ping(_) | WsMessage::Pong(_) | WsMessage::Frame(_) => {}
        }
    };
    let _ = daemon.shutdown().await;
    ended
}

/// The client's socket, which fails a read once the client has been silent
/// for [`IDLE_TIMEOUT`] while the bridge listened to it, or a write once it
/// took nothing for that long either. Bytes count rather than frames: on a
/// slow uplink one large frame takes longer than that to arrive whole, and a
/// client mid-frame can send no pong. So does a write that waited for room, since
/// only the client taking bytes makes room: on a slow downlink the bridge
/// may send one large frame for longer than that, and a client mid-frame
/// gets no ping to answer. A write that never waits proves nothing; pings
/// to a dead client fit in the kernel's buffer.
pub(super) struct ClientSocket<S> {
    socket: S,
    silence: Pin<Box<Sleep>>,
    /// The last read waited for bytes, so the bridge is listening. It is
    /// not while the daemon takes no requests, which says nothing about the
    /// client.
    listening: bool,
    /// The last write waited for room.
    write_waited: bool,
}

impl<S> ClientSocket<S> {
    pub(super) fn new(socket: S) -> Self {
        Self {
            socket,
            silence: Box::pin(tokio::time::sleep(IDLE_TIMEOUT)),
            listening: false,
            write_waited: false,
        }
    }

    fn heard(&mut self) {
        self.silence.as_mut().reset(Instant::now() + IDLE_TIMEOUT);
    }

    /// `written`, or a failure once the client was silent too long.
    fn wrote(
        &mut self,
        cx: &mut Context<'_>,
        written: Poll<io::Result<usize>>,
    ) -> Poll<io::Result<usize>> {
        match &written {
            Poll::Pending => {
                // Nobody measured its silence until now.
                if !self.write_waited && !self.listening {
                    self.heard();
                }
                self.write_waited = true;
                if self.silence.as_mut().poll(cx).is_ready() {
                    return Poll::Ready(Err(silent()));
                }
            }
            Poll::Ready(Ok(bytes)) if *bytes > 0 && self.write_waited => {
                self.write_waited = false;
                self.heard();
            }
            Poll::Ready(_) => self.write_waited = false,
        }
        written
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for ClientSocket<S> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        let before = buf.filled().len();
        let read = Pin::new(&mut this.socket).poll_read(cx, buf);
        let listened = std::mem::replace(&mut this.listening, read.is_pending());
        if buf.filled().len() > before || (read.is_pending() && !listened) {
            this.heard();
        }
        if read.is_pending() && this.silence.as_mut().poll(cx).is_ready() {
            return Poll::Ready(Err(silent()));
        }
        read
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for ClientSocket<S> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        let written = Pin::new(&mut this.socket).poll_write(cx, buf);
        this.wrote(cx, written)
    }

    fn poll_write_vectored(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        let written = Pin::new(&mut this.socket).poll_write_vectored(cx, bufs);
        this.wrote(cx, written)
    }

    fn is_write_vectored(&self) -> bool {
        self.socket.is_write_vectored()
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.socket).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.socket).poll_shutdown(cx)
    }
}

fn silent() -> io::Error {
    io::Error::new(
        io::ErrorKind::TimedOut,
        format!("the client was silent for {IDLE_TIMEOUT:?} (IDLE_TIMEOUT)"),
    )
}

/// Forwards daemon NDJSON lines to the client, one text frame each, until
/// the daemon closes its side or the client stops accepting frames, and
/// the rest of the stream as binary frames once it answers `hello` naming
/// a codec. Returns the close frame that describes how the daemon side
/// ended.
async fn daemon_to_client<R>(
    daemon: R,
    frames: mpsc::Sender<WsMessage>,
    hello: &PendingHellos,
) -> CloseFrame
where
    R: AsyncRead + Unpin,
{
    let mut reader = MessageReader::new(daemon);
    loop {
        let line = match reader.read_line().await {
            Ok(Some(line)) => line,
            Ok(None) => return daemon_closed(),
            Err(FrameError::LineTooLong { .. }) => {
                return too_large("a daemon message");
            }
            Err(error) => return daemon_failed(&error),
        };
        let switched = hello.switched_by(&line);
        let text = match String::from_utf8(line) {
            Ok(text) => text,
            Err(error) => {
                tracing::debug!(target: "rho_coding_agent::app::daemon_http::bridge", %error, "daemon sent a non-UTF-8 line");
                return close_frame(CloseCode::Error, "daemon sent invalid UTF-8".to_owned());
            }
        };
        if frames.send(WsMessage::Text(text.into())).await.is_err() {
            return client_gone();
        }
        if switched {
            let (daemon, buffered) = reader.into_parts();
            return daemon_stream_to_client(daemon, buffered, frames).await;
        }
    }
}

/// Forwards the daemon's compressed stream, `buffered` first, as binary
/// frames of what each read returns, until the daemon closes its side or
/// the client stops accepting frames.
async fn daemon_stream_to_client<R>(
    mut daemon: R,
    buffered: Vec<u8>,
    frames: mpsc::Sender<WsMessage>,
) -> CloseFrame
where
    R: AsyncRead + Unpin,
{
    if !buffered.is_empty()
        && frames
            .send(WsMessage::Binary(buffered.into()))
            .await
            .is_err()
    {
        return client_gone();
    }
    let mut read = BytesMut::with_capacity(STREAM_FRAME_BYTES);
    loop {
        match daemon
            .read_buf(&mut (&mut read).limit(STREAM_FRAME_BYTES))
            .await
        {
            Ok(0) => return daemon_closed(),
            Ok(_) => {}
            Err(error) => return daemon_failed(&error),
        }
        if frames
            .send(WsMessage::Binary(read.split().freeze()))
            .await
            .is_err()
        {
            return client_gone();
        }
        read.reserve(STREAM_FRAME_BYTES);
    }
}

fn daemon_closed() -> CloseFrame {
    close_frame(CloseCode::Normal, "daemon closed the connection".to_owned())
}

fn daemon_failed(error: &dyn std::fmt::Display) -> CloseFrame {
    tracing::debug!(target: "rho_coding_agent::app::daemon_http::bridge", %error, "daemon read failed");
    close_frame(CloseCode::Error, "daemon stream failed".to_owned())
}

/// The writer is gone, so no close frame can reach the client.
fn client_gone() -> CloseFrame {
    close_frame(CloseCode::Normal, "client gone".to_owned())
}

pub(super) fn close_frame(code: CloseCode, reason: String) -> CloseFrame {
    CloseFrame {
        code,
        reason: reason.into(),
    }
}

/// The close for a message over [`MAX_LINE_BYTES`], naming the limit.
fn too_large(what: &str) -> CloseFrame {
    close_frame(
        CloseCode::Size,
        format!("{what} exceeds MAX_LINE_BYTES ({MAX_LINE_BYTES} bytes)"),
    )
}

/// What the bridge adds to what a WebSocket's client sends the daemon.
pub(super) struct Relayed<'a> {
    /// Where the server that relays says what went wrong.
    pub(super) log: ServerLog,
    /// The server's environment, the base of the client's.
    pub(super) host_env: &'a Map<String, Value>,
    /// Whose token authenticated the WebSocket, which every `rho/hello`
    /// the client sends names to the daemon in place of whatever the
    /// client sent ([`stamp_opener`]).
    pub(super) opener: &'a Opener,
    /// Which end sends the requests.
    pub(super) flow: Flow,
}

/// Which end of a relayed WebSocket sends the requests, and so which end
/// the bridge vouches for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Flow {
    /// The WebSocket's far end asks and the daemon answers: a device's or
    /// a linked machine's connection to this daemon. Its hellos carry its
    /// opener ([`stamp_opener`]), and its requests the host's environment.
    Asks,
    /// The local end asks the WebSocket's far end, which answers: a
    /// reverse channel, on which a daemon calls a linked machine's daemon
    /// (`super::peer`). The answering daemon's own relay vouches for the
    /// asking one, so frames pass as they are, one line each. No hello is
    /// read, so the relay never switches to a codec: the asking daemon
    /// offers none (`crate::app::mesh::supervisor`), and a binary frame
    /// closes the relay.
    Answers,
}

/// One client frame, ready for the daemon.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct DaemonLine {
    /// One compact NDJSON line, `\n` included.
    pub(super) bytes: Vec<u8>,
    /// The id of a `rho/hello`, whose answer may switch the daemon's side
    /// to a codec.
    pub(super) hello: Option<RequestId>,
}

/// A daemon line over [`MAX_LINE_BYTES`] once the host environment was
/// overlaid.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct TooLarge {
    pub(super) bytes: usize,
}

/// Converts one incoming WebSocket text frame into a single compact NDJSON
/// line, `\n` included, ready for the local daemon socket.
///
/// - Valid JSON is compacted to one line, so pretty-printed messages from
///   non-Rust clients work without breaking NDJSON framing.
/// - For methods that accept `ClientEnvironment`, `host_env` is used as the
///   base environment with any entries supplied by the client overlaid on
///   top; a linked machine's entries are dropped, as its machine's
///   environment is not this one's, and would carry its project trust and
///   credentials.
/// - Invalid JSON has raw `\r`/`\n` replaced by spaces so one WebSocket frame
///   can never smuggle multiple lines; the daemon still answers with a normal
///   JSON-RPC `ParseError`.
/// - A hello names its id, so the bridge knows the answer that may switch
///   the daemon's side to a codec, and carries the WebSocket's opener
///   ([`stamp_opener`]), which the client cannot set. A hello that is not
///   JSON the daemon refuses anyway.
pub(super) fn prepare_daemon_line(
    frame: &str,
    relayed: &Relayed<'_>,
) -> Result<DaemonLine, TooLarge> {
    // Raw CR and LF are whitespace between JSON tokens and invalid inside
    // strings, so flattening them first changes no valid frame, and the
    // daemon parses exactly the line the bridge parsed.
    let frame = if frame.contains(['\r', '\n']) {
        Cow::Owned(frame.replace(['\r', '\n'], " "))
    } else {
        Cow::Borrowed(frame)
    };
    let mut hello = None;
    let parsed = match relayed.flow {
        Flow::Asks => serde_json::from_str::<Value>(&frame).ok(),
        Flow::Answers => None,
    };
    let mut bytes = match parsed {
        Some(mut value) => {
            let overlay = match relayed.opener {
                Opener::Machine(_) => Overlay::Replace,
                Opener::Device(..) => Overlay::Merge,
            };
            apply_host_environment(&mut value, relayed.host_env, overlay);
            let is_hello = value.get("method").and_then(Value::as_str) == Some(HELLO);
            if is_hello {
                stamp_opener(&mut value, relayed.opener);
            }
            let bytes = serde_json::to_vec(&value).expect("a serde_json::Value always serializes");
            if is_hello {
                hello = hello_id(&bytes);
            }
            bytes
        }
        None => frame.into_owned().into_bytes(),
    };
    if bytes.len() > MAX_LINE_BYTES {
        return Err(TooLarge { bytes: bytes.len() });
    }
    bytes.push(b'\n');
    Ok(DaemonLine { bytes, hello })
}

/// Sets what a hello's params say opened its connection to `opener`, so
/// the daemon hears only the bridge's word for it: `bridge_device` for a
/// device, or `bridge_peer` for a linked machine, with the role `agent` and
/// no capability, so its connection never answers for a person here.
/// Whatever the client sent of these is replaced. Params that are not an
/// object become one carrying `opener` alone; the daemon refuses such a
/// hello either way.
fn stamp_opener(hello: &mut Value, opener: &Opener) {
    let Some(object) = hello.as_object_mut() else {
        return;
    };
    let mut params = match object.remove("params") {
        Some(Value::Object(params)) => params,
        _ => Map::new(),
    };
    params.remove("bridge_device");
    params.remove("bridge_generation");
    params.remove("bridge_peer");
    match opener {
        Opener::Device(name, generation) => {
            params.insert(
                "bridge_generation".to_owned(),
                Value::from(generation.as_str()),
            );
            params.insert("bridge_device".to_owned(), Value::from(name.as_str()));
        }
        Opener::Machine(peer) => {
            let peer = serde_json::to_value(peer).expect("an identity encodes");
            params.insert("bridge_peer".to_owned(), peer);
            params.insert("role".to_owned(), Value::from("agent"));
            params.insert("capabilities".to_owned(), Value::Array(Vec::new()));
        }
    }
    object.insert("params".to_owned(), Value::Object(params));
}

/// The variables a bridge gives requests for sessions on this machine: its
/// process's own, but for `RHO_TRUST_PROJECT_HOOKS`, which would trust hooks
/// for clients that said nothing of them, whatever Rho's setting shows, and
/// `RHO_SESSION_ID`: who writes through a bridge that a session's command
/// started is not that session's agent.
pub(crate) fn host_environment(process: ClientEnvironment) -> Map<String, Value> {
    process
        .into_iter()
        .filter(|(name, _)| {
            [TRUST_PROJECT_HOOKS_ENV, SESSION_ID_ENV]
                .iter()
                .all(|dropped| !client_variables::same_name(name, dropped))
        })
        .map(|(name, value)| (name, Value::String(value)))
        .collect()
}

/// How [`apply_host_environment`] makes a request's environment of the
/// client's.
#[derive(Clone, Copy)]
enum Overlay {
    /// The host's, with the client's entries over it.
    Merge,
    /// The host's alone, whatever the client sent.
    Replace,
}

/// For environment-bearing protocol requests, overlays client-provided
/// `params.environment` entries onto `host_env` (or supplies `host_env` when
/// `environment` is omitted), or, with [`Overlay::Replace`], puts
/// `host_env` in their place. A non-object `environment` the client's
/// entries would merge with is left alone so the daemon still rejects it
/// with `InvalidParams`.
fn apply_host_environment(message: &mut Value, host_env: &Map<String, Value>, overlay: Overlay) {
    let Some(object) = message.as_object_mut() else {
        return;
    };
    let takes_environment = object
        .get("method")
        .and_then(Value::as_str)
        .is_some_and(|method| ENVIRONMENT_METHODS.contains(&method));
    if !takes_environment {
        return;
    }
    let Some(params) = object.get_mut("params").and_then(Value::as_object_mut) else {
        return;
    };
    let environment = match (params.remove("environment"), overlay) {
        (_, Overlay::Replace) | (None, Overlay::Merge) => Value::Object(host_env.clone()),
        (Some(Value::Object(client)), Overlay::Merge) => {
            let mut merged = host_env.clone();
            merged.extend(client);
            Value::Object(merged)
        }
        (Some(malformed), Overlay::Merge) => malformed,
    };
    params.insert("environment".to_owned(), environment);
}

/// The id of the hello `line` as the daemon reads it, which its answer
/// echoes; none when the daemon cannot read it as a request.
fn hello_id(line: &[u8]) -> Option<RequestId> {
    match Message::parse(line) {
        Ok(Message::Request(request)) => Some(request.id),
        _ => None,
    }
}

#[cfg(test)]
#[path = "bridge_tests.rs"]
mod tests;
