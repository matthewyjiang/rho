//! One connection of `rho mcp serve --http`, and how long an upgrade in
//! place (`app::http_upgrade`) waits for it: until it closes, unless it
//! carries a host's event stream, which stays open as long as the host keeps
//! it.
//!
//! It counts from when it is accepted, not from when it is found to carry a
//! call: by then the drain may have found nothing under way and re-executed.
//! It counts until it closes, not until its response's body drops: hyper
//! drops a body before it writes and flushes the body's end, and a
//! re-execution in that gap cuts the response short. Once an upgrade begins,
//! a connection with nothing left to read or serve closes at once, so an idle
//! one holds up no upgrade.

use std::{
    convert::Infallible,
    future::{poll_fn, Future},
    io,
    sync::{Arc, Mutex, PoisonError},
    task::Poll,
};

use hyper::{body::Incoming, header, Method, Request, Response};
use hyper_util::rt::TokioIo;
use tokio::net::TcpStream;

use super::Body;
use crate::app::{
    http_newcomers::{self, Newcomer, Watched},
    http_upgrade::{Call, Drain},
};

/// A connection's place among the calls under way, until taken.
type Counted = Arc<Mutex<Option<Call>>>;

/// Serves the requests on `stream` with `handle` until the client closes it
/// or, while it is `newcomer`, it hits a newcomer's limit, or `drain`
/// begins; then it closes once it answered the request it serves
/// and any that waits in the socket. A request whose head hyper has read only
/// part of by then is still answered if it is the connection's first; a later
/// one is not, nor is one sent before the answer ahead of it. Counted in
/// `drain` from this call on, before the future is first polled.
pub(super) fn serve<F>(
    stream: TcpStream,
    newcomer: Newcomer,
    drain: &Drain,
    handle: impl Fn(Request<Incoming>) -> F + Send + 'static,
) -> impl Future<Output = ()> + Send + 'static
where
    F: Future<Output = Response<Body>> + Send + 'static,
{
    let counted = Arc::new(Mutex::new(Some(drain.calls().enter())));
    let began = drain.began();
    async move {
        let served = with_unread(stream).map(|(stream, unread)| {
            let stream = newcomer.watch(stream);
            serve_counted(stream, unread, counted, began, handle)
        });
        let ended = match served {
            Ok(serving) => newcomer.serve(serving).await.unwrap_or(Ok(())),
            Err(error) => Err(error.into()),
        };
        if let Err(error) = ended {
            tracing::debug!(error = %format!("{error:#}"), "MCP HTTP connection ended");
        }
    }
}

async fn serve_counted<F>(
    stream: Watched<TcpStream>,
    unread: impl Fn() -> bool,
    counted: Counted,
    began: impl Future<Output = ()>,
    handle: impl Fn(Request<Incoming>) -> F,
) -> anyhow::Result<()>
where
    F: Future<Output = Response<Body>>,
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
    let connection = http_newcomers::http1().serve_connection(TokioIo::new(stream), handler);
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
