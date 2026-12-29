//! The connections of an HTTP server that have not signed in: carried no
//! request with a valid token yet. Whoever reaches the port can open them,
//! so at most [`MAX_NEWCOMERS`] are open at once, and each has
//! [`REQUEST_TIMEOUT`] to send a request; the server's own time to answer it
//! doesn't count. One that signs in stops being a
//! newcomer for as long as it lasts, however quiet: a WebSocket, a host's
//! event stream, or a connection a host keeps open between two calls.
//!
//! At the limit a new connection is taken and an older one closed. Refusing
//! the new one instead would let whoever holds that many connections keep every device out. Which one closes is [`crowded_out`]'s choice.
//!
//! `rho daemon serve --http` and `rho mcp serve --http` share this. It knows
//! nothing of the process it runs in, and servers that share one
//! [`Newcomers`] share its limit.

use std::{
    collections::{HashMap, VecDeque},
    fmt,
    future::{pending, Future},
    io,
    net::{IpAddr, SocketAddr},
    pin::Pin,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    task::{Context, Poll, Waker},
    time::Duration,
};

use hyper::{
    body::{Body, Frame, SizeHint},
    server::conn::http1,
};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    sync::{oneshot, OwnedSemaphorePermit, Semaphore},
    time::{sleep_until, Instant},
};

use super::{http_refusal_log::RefusalLog, server_log::ServerLog};
use rho_other_agents::accept::open_file_limit;

/// The most connections open at once that have not signed in, where the
/// limit on open files allows ([`limit_within`]).
//
// Measured on both servers (one Linux machine, 24 cores): 50 devices signing
// in at once over a 300 ms link with 10% loss all got in and closed none, so
// it leaves room for five times that. Behind a proxy, where all clients have
// one address, 60 of 60 devices got in against 5,000 new connections a second
// without a valid token, from the file store and through gnome-keyring. At
// the fastest flood one machine makes, from the device's own address and with
// gnome-keyring, 59 of 60 did, and with a limit of 64, 22. 2,000 half-sent
// requests held at most 274 files open in the bridge and 533 in the MCP
// server, of the 65,536 (macOS: 10,240) each asks for.
pub(crate) const MAX_NEWCOMERS: usize = 256;

/// The longest a newcomer may take to send a request, its body included,
/// from its first byte, and the longest it may stay open without sending
/// one.
//
// Measured over a slow link (one Linux machine, netem): the slowest of 400
// request heads took 3.3 s to arrive at 300 ms and 10% loss, and of 380 at
// 600 ms and 30% loss 5.9 s. rho's own clients wait 30 s for an answer
// (`mesh::dial_budget`).
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// The longest request head read, from anyone: hyper answers a longer one
/// `431`.
//
// hyper's own limit is about 400 KiB, which times MAX_NEWCOMERS is 100 MiB.
// What rho's clients send is under 1 KiB; the rest is room for what a browser
// or a proxy adds.
const MAX_HEAD_BYTES: usize = 64 * 1024;

/// How the servers read HTTP/1.1. hyper's own `header_read_timeout` stays
/// off, as it also runs between two requests, and so would close a signed-in
/// host's quiet connection; [`REQUEST_TIMEOUT`] does its work.
pub(crate) fn http1() -> http1::Builder {
    let mut builder = http1::Builder::new();
    builder
        .header_read_timeout(None)
        .max_header_size(MAX_HEAD_BYTES);
    builder
}

/// The newcomers of one server, or of several that share a limit.
#[derive(Clone)]
pub(crate) struct Newcomers(Arc<Shared>);

struct Shared {
    /// The most open at once.
    limit: usize,
    /// `limit` permits, one held by each until it signs in or its socket is
    /// closed.
    places: Arc<Semaphore>,
    open: Mutex<Open>,
    crowded: RefusalLog,
    late: RefusalLog,
}

#[derive(Default)]
struct Open {
    /// In the order they connected.
    newcomers: VecDeque<Entry>,
    next_id: u64,
}

struct Entry {
    id: u64,
    address: IpAddr,
    state: Arc<Mutex<State>>,
    /// Tells the connection to close, as the server is full.
    close: oneshot::Sender<()>,
}

impl Newcomers {
    /// Newcomers of the server that logs to `log`, as many
    /// as this process's limit on open files leaves room for now: raise that
    /// first.
    pub(crate) fn new(log: ServerLog) -> Self {
        Self::with_limit(log, limit_within(open_file_limit()))
    }

    /// Newcomers of which at most `limit` are open at once.
    pub(crate) fn with_limit(log: ServerLog, limit: usize) -> Self {
        Self(Arc::new(Shared {
            limit,
            places: Arc::new(Semaphore::new(limit)),
            open: Mutex::default(),
            crowded: RefusalLog::new(log, "connections closed at the sign-in limit"),
            late: RefusalLog::new(log, "requests that took too long to arrive"),
        }))
    }

    /// Counts the connection just accepted from `peer`. At the limit it has
    /// another close first and waits until it did, so a server that accepts
    /// faster than it closes never has more open. That wait is short: closing
    /// waits for no client.
    pub(crate) async fn admit(&self, peer: SocketAddr) -> Newcomer {
        let places = &self.0.places;
        let place = match Arc::clone(places).try_acquire_owned() {
            Ok(place) => place,
            Err(_) => {
                self.crowd_out(peer.ip());
                Arc::clone(places)
                    .acquire_owned()
                    .await
                    .expect("the places are never closed")
            }
        };
        let (close, closing) = oneshot::channel();
        let state = Arc::new(Mutex::new(State::Quiet {
            since: Instant::now(),
        }));
        let mut open = lock(&self.0.open);
        let id = open.next_id;
        open.next_id += 1;
        open.newcomers.push_back(Entry {
            id,
            address: peer.ip(),
            state: Arc::clone(&state),
            close,
        });
        drop(open);
        Newcomer {
            connection: Arc::new(Connection {
                newcomers: Arc::clone(&self.0),
                id,
                peer,
                state,
                place: Mutex::new(Some(place)),
            }),
            closing,
        }
    }

    /// Tells one to close, for a connection from `arriving`.
    fn crowd_out(&self, arriving: IpAddr) {
        let mut open = lock(&self.0.open);
        let index = crowded_out(&open.newcomers, arriving);
        // None when all are closing already.
        if let Some(entry) = open.newcomers.remove(index) {
            let _ = entry.close.send(());
        }
    }
}

/// How many newcomers fit when the process may have `open_files` files open:
/// a server holds two for each (`http_connection::with_unread`), so a quarter leaves it half.
fn limit_within(open_files: Option<u64>) -> usize {
    let room = open_files.map_or(usize::MAX, |files| {
        usize::try_from(files / 4).unwrap_or(usize::MAX)
    });
    MAX_NEWCOMERS.min(room).max(1)
}

/// Which of `newcomers` closes for one more, from `arriving`: of the address
/// with the most, that one counted, the oldest whose request has not arrived,
/// else its oldest.
///
/// So whoever fills the server from one address closes only their own. Behind
/// a tunnel or a proxy every client has one address, and there a device is
/// safe once its request arrived, while its token is checked, unless that many
/// others wait for the same.
fn crowded_out(newcomers: &VecDeque<Entry>, arriving: IpAddr) -> usize {
    let mut counts = HashMap::from([(arriving, 1)]);
    for newcomer in newcomers {
        *counts.entry(newcomer.address).or_default() += 1;
    }
    let most = counts.values().copied().max().unwrap_or_default();
    let mut oldest = None;
    for (index, newcomer) in newcomers.iter().enumerate() {
        if counts[&newcomer.address] != most {
            continue;
        }
        if !matches!(*lock(&newcomer.state), State::Answering) {
            return index;
        }
        oldest.get_or_insert(index);
    }
    oldest.unwrap_or_default()
}

/// One connection, from when it is accepted. Serve it with [`Self::serve`],
/// over the stream [`Self::watch`] returns.
pub(crate) struct Newcomer {
    connection: Arc<Connection>,
    closing: oneshot::Receiver<()>,
}

/// Where a request handler tells how far the client on its connection is.
#[derive(Clone)]
pub(crate) struct Progress(Arc<Connection>);

impl Progress {
    /// The request arrived, as far as the handler reads it before it knows
    /// who sent it: from here on the client waits for the server.
    pub(crate) fn arrived(&self) {
        let mut state = lock(&self.0.state);
        if matches!(*state, State::Quiet { .. } | State::Sending { .. }) {
            *state = State::Answering;
        }
    }

    /// Whether part of a request arrived and the rest has not, so nothing
    /// was done for it yet.
    pub(crate) fn is_arriving(&self) -> bool {
        matches!(*lock(&self.0.state), State::Sending { .. })
    }

    /// Runs `handling` a request, whose end is when the server has its answer:
    /// from then on it is up to the client again, to read it or to send
    /// another.
    pub(crate) async fn until_answered<T>(&self, handling: impl Future<Output = T>) -> T {
        let answer = handling.await;
        let mut state = lock(&self.0.state);
        if matches!(*state, State::Sending { .. } | State::Answering) {
            *state = State::Quiet {
                since: Instant::now(),
            };
        }
        answer
    }

    /// `body`, whose end is when the request [arrived](Self::arrived).
    pub(crate) fn arriving<B: Body + Unpin>(&self, body: B) -> Arriving<B> {
        if body.is_end_stream() {
            self.arrived();
        }
        Arriving {
            body,
            progress: self.clone(),
        }
    }

    /// A request carried a valid token, which frees the connection of the
    /// limits here for as long as it lasts.
    pub(crate) fn signed_in(&self) {
        let mut state = lock(&self.0.state);
        if matches!(*state, State::SignedIn) {
            return;
        }
        *state = State::SignedIn;
        drop(state);
        self.0.leave();
    }
}

/// A request's body, as [`Progress::arriving`] describes.
pub(crate) struct Arriving<B> {
    body: B,
    progress: Progress,
}

impl<B: Body + Unpin> Body for Arriving<B> {
    type Data = B::Data;
    type Error = B::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        let frame = Pin::new(&mut self.body).poll_frame(cx);
        if matches!(frame, Poll::Ready(None)) || self.body.is_end_stream() {
            self.progress.arrived();
        }
        frame
    }

    fn is_end_stream(&self) -> bool {
        self.body.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.body.size_hint()
    }
}

struct Connection {
    newcomers: Arc<Shared>,
    id: u64,
    peer: SocketAddr,
    state: Arc<Mutex<State>>,
    /// Its place among the newcomers, while it has one.
    place: Mutex<Option<OwnedSemaphorePermit>>,
}

enum State {
    /// It has sent no part of a request the server has yet to answer.
    Quiet {
        since: Instant,
    },
    /// It is sending a request, `since` its first byte.
    Sending {
        since: Instant,
    },
    /// Its request arrived, and the server is answering it.
    Answering,
    SignedIn,
    /// It is being closed, after `answer` if it sent any of a request.
    Closed {
        answer: Option<String>,
    },
}

/// The limit a newcomer hit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Limit {
    /// Too many were open: the most there may be.
    Crowded(usize),
    /// Its request took longer than [`REQUEST_TIMEOUT`] to arrive.
    Late,
}

impl fmt::Display for Limit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Crowded(limit) => write!(f, "too many waiting to sign in (limit {limit})"),
            Self::Late => write!(
                f,
                "its request took too long to arrive (limit {} s)",
                REQUEST_TIMEOUT.as_secs()
            ),
        }
    }
}

impl Limit {
    /// What the client is answered whose request had `arrived`, or not
    /// wholly. Only the latter is told to try again: the server may have
    /// acted on a request that arrived, as on a pairing's code, which is good
    /// once.
    fn answer(self, arrived: bool) -> String {
        let (status, reason) = match self {
            Self::Crowded(limit) => {
                let reason = format!("too many connections waiting to sign in (limit {limit})");
                if arrived {
                    ("503 Service Unavailable", reason)
                } else {
                    (
                        "503 Service Unavailable\r\nretry-after: 1",
                        format!("{reason}; try again"),
                    )
                }
            }
            Self::Late => (
                "408 Request Timeout",
                format!(
                    "the request took too long to arrive (limit {} s)",
                    REQUEST_TIMEOUT.as_secs()
                ),
            ),
        };
        format!(
            "HTTP/1.1 {status}\r\ncontent-type: text/plain\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{reason}",
            reason.len()
        )
    }
}

impl Connection {
    /// Notes that bytes came from the client.
    fn heard(&self) {
        let mut state = lock(&self.state);
        if matches!(*state, State::Quiet { .. }) {
            *state = State::Sending {
                since: Instant::now(),
            };
        }
    }

    /// The earliest its time can run out, `None` once it no longer can.
    fn deadline(&self) -> Option<Instant> {
        match *lock(&self.state) {
            State::Quiet { since } | State::Sending { since } => Some(since + REQUEST_TIMEOUT),
            // Its time starts anew with the answer.
            State::Answering => Some(Instant::now() + REQUEST_TIMEOUT),
            State::SignedIn | State::Closed { .. } => None,
        }
    }

    /// Marks the connection closed for `why`, and logs it, unless
    /// it signed in, or is not late after all. Whether it is closed now.
    /// One that only stayed quiet is not said: a proxy or a browser keeps
    /// such connections open as a matter of course.
    fn close(&self, why: Limit) -> bool {
        let mut state = lock(&self.state);
        let (since, answer) = match &*state {
            State::Quiet { since } => (Some(*since), None),
            State::Sending { since } => (Some(*since), Some(why.answer(/*arrived*/ false))),
            State::Answering => (None, Some(why.answer(/*arrived*/ true))),
            State::SignedIn | State::Closed { .. } => return false,
        };
        let late = since.is_some_and(|since| since.elapsed() >= REQUEST_TIMEOUT);
        if why == Limit::Late && !late {
            return false;
        }
        let has_request = answer.is_some();
        *state = State::Closed { answer };
        drop(state);
        let log = match why {
            Limit::Crowded(_) => &self.newcomers.crowded,
            Limit::Late if has_request => &self.newcomers.late,
            Limit::Late => return true,
        };
        log.log(format_args!(
            "closed a connection from {}: {why}",
            self.peer
        ));
        true
    }

    /// Ends counting it as a newcomer.
    fn leave(&self) {
        let mut open = lock(&self.newcomers.open);
        if let Ok(index) = open
            .newcomers
            .binary_search_by_key(&self.id, |newcomer| newcomer.id)
        {
            open.newcomers.remove(index);
        }
        drop(open);
        lock(&self.place).take();
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.leave();
    }
}

impl Newcomer {
    /// Where the connection's request handler tells how far the client is.
    pub(crate) fn progress(&self) -> Progress {
        Progress(Arc::clone(&self.connection))
    }

    /// The connection's `stream`, which notes when a request begins.
    /// Dropped as [`Self::serve`] closes it, it answers a request under way
    /// with the limit it hit.
    pub(crate) fn watch<S: AsyncRead + AsyncWrite + Unpin>(&self, stream: S) -> Watched<S> {
        Watched {
            stream,
            connection: Arc::clone(&self.connection),
        }
    }

    /// Runs `serving`, which owns the watched stream, until it ends or the
    /// connection hits a limit, which drops it: `None` then.
    pub(crate) async fn serve<T>(mut self, serving: impl Future<Output = T>) -> Option<T> {
        tokio::select! {
            ended = serving => Some(ended),
            () = self.closed() => None,
        }
    }

    /// Resolves once the connection hit a limit.
    async fn closed(&mut self) {
        loop {
            let Some(deadline) = self.connection.deadline() else {
                return pending().await;
            };
            let why = tokio::select! {
                told = &mut self.closing => match told {
                    Ok(()) => Limit::Crowded(self.connection.newcomers.limit),
                    // It signed in, which dropped the sender.
                    Err(_) => return pending().await,
                },
                () = sleep_until(deadline) => Limit::Late,
            };
            if self.connection.close(why) {
                return;
            }
            if matches!(why, Limit::Crowded(_)) {
                // It signed in just as it was picked.
                return pending().await;
            }
        }
    }
}

/// A connection's stream, as [`Newcomer::watch`] describes.
pub(crate) struct Watched<S: AsyncRead + AsyncWrite + Unpin> {
    // Declared first, so it closes before the connection stops counting.
    stream: S,
    connection: Arc<Connection>,
}

impl<S: AsyncRead + AsyncWrite + Unpin> Drop for Watched<S> {
    fn drop(&mut self) {
        let state = lock(&self.connection.state);
        let State::Closed {
            answer: Some(answer),
        } = &*state
        else {
            return;
        };
        // As much as the socket takes at once: a client that reads nothing
        // must not hold the connection open.
        let _ = Pin::new(&mut self.stream)
            .poll_write(&mut Context::from_waker(Waker::noop()), answer.as_bytes());
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin> AsyncRead for Watched<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let before = buf.filled().len();
        let read = Pin::new(&mut self.stream).poll_read(cx, buf);
        if buf.filled().len() > before {
            self.connection.heard();
        }
        read
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin> AsyncWrite for Watched<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.stream).poll_write(cx, buf)
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.stream).poll_write_vectored(cx, bufs)
    }

    fn is_write_vectored(&self) -> bool {
        self.stream.is_write_vectored()
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
#[path = "http_newcomers_tests.rs"]
mod tests;
