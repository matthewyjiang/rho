//! The connections of an HTTP server: `rho daemon serve --http`, `rho mcp
//! serve --http`, and the addresses the daemon listens on itself
//! (`app::daemon_listen`). What a request is answered is each server's; how
//! a connection is accepted, limited until it signs in
//! (`app::http_newcomers`), and closed as the server ends is the same for
//! all.
//!
//! As a server ends or upgrades in place (`app::http_upgrade`), its drain
//! waits for each connection until it closes, unless it carries a host's
//! event stream, which stays open as long as the host keeps it, or became a
//! WebSocket, which is counted itself.
//!
//! It counts from when it is accepted, not from when it is found to carry a
//! call: by then the drain may have found nothing under way and re-executed.
//! It counts until it closes, not until its response's body drops: hyper
//! drops a body before it writes and flushes the body's end, and a
//! re-execution in that gap cuts the response short. Once a drain begins,
//! a connection with nothing left to read or serve closes at once, so an idle
//! one holds up no upgrade.

use std::{
    convert::Infallible,
    future::{poll_fn, Future},
    io,
    net::SocketAddr,
    sync::{Arc, Mutex, PoisonError},
    task::Poll,
};

use bytes::Bytes;
use http_body_util::combinators::BoxBody;
use hyper::{body::Incoming, header, Method, Request, Response};
use hyper_util::rt::TokioIo;
use tokio::net::{TcpListener, TcpStream};

use super::{
    http_newcomers::{self, Newcomer, Newcomers, Progress, Watched},
    http_upgrade::{Call, Drain},
    server_log::ServerLog,
};
use rho_other_agents::accept::Accepting;

/// The body of every answer.
pub(crate) type Body = BoxBody<Bytes, Infallible>;

/// What a drain does with a connection that sent only part of a request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HalfSent {
    /// Waits for the rest, at most until the drain's limit.
    Awaited,
    /// Closes it, as nothing was done for it yet: whoever sends slowly holds
    /// up no daemon.
    Dropped,
}

/// Serves each connection `listener` accepts with `handle` until `until`
/// resolves, and returns its output. `newcomers` limits those that have not
/// signed in, which `handle` tells through the [`Progress`] it gets with
/// each request and its client's address. `drain` counts each connection
/// from here on, and tells it to close. What goes wrong goes to `log`.
pub(crate) async fn accept_until<F, U>(
    mut listener: &TcpListener,
    newcomers: &Newcomers,
    drain: &Drain,
    half_sent: HalfSent,
    log: ServerLog,
    handle: impl Fn(Request<Incoming>, SocketAddr, Progress) -> F + Clone + Send + 'static,
    until: impl Future<Output = U>,
) -> io::Result<U>
where
    F: Future<Output = Response<Body>> + Send + 'static,
{
    let mut accepting = Accepting::new(|notice| log.warn(format_args!("{notice}")));
    tokio::pin!(until);
    loop {
        let (stream, peer) = tokio::select! {
            // First, so a connection made as the server ends waits for its
            // successor on the socket it hands on.
            biased;
            ended = &mut until => return Ok(ended),
            accepted = accepting.next(&mut listener) => accepted?,
        };
        // Each message of a stream goes out as its own small frame (a text
        // delta is about 250 bytes). Nagle would hold each one while an
        // earlier one is unacknowledged: up to a round trip per frame.
        if let Err(error) = stream.set_nodelay(true) {
            tracing::debug!(target: "rho_coding_agent::app::http_connection", %error, "could not set TCP_NODELAY on an HTTP connection");
        }
        let newcomer = newcomers.admit(peer).await;
        let handle = handle.clone();
        tokio::spawn(serve(
            stream,
            newcomer,
            drain,
            half_sent,
            move |request, progress| handle(request, peer, progress),
        ));
    }
}

/// A connection's place among the calls under way, until taken.
type Counted = Arc<Mutex<Option<Call>>>;

/// Serves the requests on `stream` with `handle` until the client closes it
/// or, while it is `newcomer`, it hits a newcomer's limit, or `drain`
/// begins; then it closes once it answered the request it serves
/// and any that waits in the socket. A request whose head hyper has read only
/// part of by then is still answered if it is the connection's first; a later
/// one is not, nor is one sent before the answer ahead of it, and none is
/// where `half_sent` ones are dropped. One the drain leaves open ends once it
/// is over. Counted in `drain` from this call on,
/// before the future is first polled.
fn serve<F>(
    stream: TcpStream,
    newcomer: Newcomer,
    drain: &Drain,
    half_sent: HalfSent,
    handle: impl Fn(Request<Incoming>, Progress) -> F + Send + 'static,
) -> impl Future<Output = ()> + Send + 'static
where
    F: Future<Output = Response<Body>> + Send + 'static,
{
    let counted = Arc::new(Mutex::new(Some(drain.calls().enter())));
    let (began, over) = (drain.began(), drain.over.clone());
    async move {
        let served = with_unread(stream).map(|(stream, unread)| {
            let progress = newcomer.progress();
            let sending = progress.clone();
            let cut_off = move || half_sent == HalfSent::Dropped && sending.is_arriving();
            let handle = move |request| {
                let handling = handle(request, progress.clone());
                let progress = progress.clone();
                async move { progress.until_answered(handling).await }
            };
            let stream = newcomer.watch(stream);
            serve_counted(stream, unread, cut_off, counted, began, handle)
        });
        let ended = match served {
            Ok(serving) => tokio::select! {
                ended = newcomer.serve(serving) => ended.unwrap_or(Ok(())),
                () = over.cancelled() => Ok(()),
            },
            Err(error) => Err(error.into()),
        };
        if let Err(error) = ended {
            tracing::debug!(target: "rho_coding_agent::app::http_connection", error = %format!("{error:#}"), "an HTTP connection ended");
        }
    }
}

async fn serve_counted<F>(
    stream: Watched<TcpStream>,
    unread: impl Fn() -> bool,
    cut_off: impl Fn() -> bool,
    counted: Counted,
    began: impl Future<Output = ()>,
    handle: impl Fn(Request<Incoming>) -> F,
) -> anyhow::Result<()>
where
    F: Future<Output = Response<Body>> + Send + 'static,
{
    let handler = hyper::service::service_fn(move |request: Request<Incoming>| {
        let counted = Arc::clone(&counted);
        // A POST's answer is an event stream too, one that ends with it.
        let is_get = request.method() == Method::GET;
        let response = handle(request);
        async move {
            let mut response = response.await;
            if is_get && is_event_stream(&response) {
                // Closes with the stream, so no call follows uncounted.
                let close = header::HeaderValue::from_static("close");
                response.headers_mut().insert(header::CONNECTION, close);
                counted
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .take();
            }
            Ok::<_, Infallible>(response)
        }
    });
    let connection = http_newcomers::http1()
        .serve_connection(TokioIo::new(stream), handler)
        .with_upgrades();
    tokio::pin!(connection);
    tokio::select! {
        ended = connection.as_mut() => return Ok(ended?),
        () = began => {}
    }
    // hyper closes a connection it has read no request on, though one may be
    // waiting in the socket, so it reads what is there first.
    let ended = poll_fn(|cx| match connection.as_mut().poll(cx) {
        Poll::Ready(ended) => Poll::Ready(Some(ended)),
        Poll::Pending if unread() => Poll::Pending,
        Poll::Pending => Poll::Ready(None),
    })
    .await;
    if let Some(ended) = ended {
        return Ok(ended?);
    }
    if cut_off() {
        return Ok(());
    }
    connection.as_mut().graceful_shutdown();
    Ok(connection.await?)
}

/// `stream`, and whether bytes the client sent wait in it unread. That asks
/// the socket itself: tokio finds a stream unreadable until its reactor next
/// runs, whatever has already arrived. hyper owns the stream, so this takes a
/// second descriptor for as long as the connection lasts.
fn with_unread(stream: TcpStream) -> io::Result<(TcpStream, impl Fn() -> bool)> {
    let stream = stream.into_std()?;
    let socket = stream.try_clone()?;
    let unread = move || socket.peek(&mut [0]).is_ok_and(|bytes| bytes > 0);
    Ok((TcpStream::from_std(stream)?, unread))
}

fn is_event_stream(response: &Response<Body>) -> bool {
    response
        .headers()
        .get(header::CONTENT_TYPE)
        .is_some_and(|kind| kind.as_bytes().starts_with(b"text/event-stream"))
}

#[cfg(test)]
#[path = "http_connection_tests.rs"]
mod tests;
