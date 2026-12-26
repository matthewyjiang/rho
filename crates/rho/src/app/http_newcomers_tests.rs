use bytes::Bytes;
use http_body_util::{BodyExt as _, Full};
use hyper::{body::Incoming, service::service_fn, Request, Response};
use hyper_util::rt::TokioIo;
use pretty_assertions::assert_eq;
use tokio::{
    io::{duplex, AsyncReadExt, AsyncWriteExt, DuplexStream},
    task::JoinHandle,
    time::timeout,
};

use super::*;

const REQUEST: &str = "GET / HTTP/1.1\r\nhost: localhost\r\n\r\n";
const EXPECTS: &str =
    "POST / HTTP/1.1\r\nhost: localhost\r\nexpect: 100-continue\r\ncontent-length: 4\r\n\r\nbody";
const HALF: &str = "GET / HTTP/1.1\r\n";
const HALF_BODY: &str = "POST / HTTP/1.1\r\nhost: localhost\r\ncontent-length: 9\r\n\r\nhalf";

fn from(host: u8) -> SocketAddr {
    SocketAddr::from(([192, 168, 1, host], 1024))
}

/// What it is, the last byte of each connection's address in the order they
/// connect, what the first does, and which are closed.
type Case = (&'static str, &'static [u8], fn(&Progress), &'static [usize]);

// Covers: whoever fills the server closes only their own connections, the
// oldest first; a device elsewhere keeps the one it opened before; behind a
// proxy, with one address for all, so does a client whose request arrived;
// and one that signed in is neither counted nor closed.
// Owner: the shared newcomers' limit.
#[tokio::test]
async fn at_the_limit_the_oldest_of_the_busiest_address_closes() {
    const LIMIT: usize = 4;
    let nothing: fn(&Progress) = |_| {};
    let cases: [Case; 5] = [
        ("one address", &[2, 2, 2, 2, 2, 2], nothing, &[0, 1]),
        ("a device before", &[1, 2, 2, 2, 2], nothing, &[1]),
        ("an address each", &[1, 2, 3, 4, 5], nothing, &[0]),
        (
            "one address, the first being answered",
            &[2, 2, 2, 2, 2],
            Progress::arrived,
            &[1],
        ),
        (
            "one address, the first signed in",
            &[2, 2, 2, 2, 2],
            Progress::signed_in,
            &[],
        ),
    ];
    for (case, hosts, first, expected) in cases {
        let newcomers = Newcomers::with_limit(ServerLog::Stderr("test"), LIMIT);
        let mut open = Vec::new();
        for &host in hosts {
            // Waits until the one it takes the place of closed.
            let newcomer = newcomers.admit(from(host)).await;
            if open.is_empty() {
                first(&newcomer.progress());
            }
            open.push(tokio::spawn(newcomer.serve(pending::<()>())));
        }
        let mut closed = Vec::new();
        for (index, serving) in open.into_iter().enumerate() {
            serving.abort();
            if matches!(serving.await, Ok(None)) {
                closed.push(index);
            }
        }
        assert_eq!(closed, expected, "{case}");
    }
}

/// What the server does with a request that arrived.
#[derive(Clone, Copy)]
enum Handler {
    Answers,
    /// Answers after ten times REQUEST_TIMEOUT, as one that waits for a
    /// locked keyring may.
    AnswersLate,
    SignsIn,
}

/// The most the connections hold unread.
const UNREAD: usize = 1024;

/// Bounds, on the tests' paused clock, a wait only a failure lets run out.
const TRIPWIRE: Duration = Duration::from_secs(24 * 60 * 60);

/// Serves one connection, its requests with `handler`.
async fn connect(handler: Handler) -> (DuplexStream, JoinHandle<()>) {
    let (client, server) = duplex(UNREAD);
    (client, serve(server, handler).await)
}

/// [`connect`], over `server`.
async fn serve(server: DuplexStream, handler: Handler) -> JoinHandle<()> {
    let newcomer = Newcomers::with_limit(ServerLog::Stderr("test"), 1)
        .admit(from(1))
        .await;
    let progress = newcomer.progress();
    let answer = service_fn(move |request: Request<Incoming>| {
        let progress = progress.clone();
        async move {
            let handling = async {
                progress.arriving(request.into_body()).collect().await?;
                let answer = Bytes::from_static(b"answered");
                match handler {
                    Handler::Answers => {}
                    // timing-ok: the tests that connect run on a paused clock.
                    Handler::AnswersLate => tokio::time::sleep(REQUEST_TIMEOUT * 10).await,
                    Handler::SignsIn => progress.signed_in(),
                }
                Ok::<_, hyper::Error>(Response::new(Full::new(answer)))
            };
            progress.until_answered(handling).await
        }
    });
    let connection = http1().serve_connection(TokioIo::new(newcomer.watch(server)), answer);
    tokio::spawn(async move { drop(newcomer.serve(connection).await) })
}

async fn answered(client: &mut DuplexStream) {
    let mut read = Vec::new();
    while !read.ends_with(b"answered") {
        assert_ne!(client.read_buf(&mut read).await.unwrap(), 0);
    }
}

// Covers: a client that sends no request, or only part of one's head or
// body, is closed after REQUEST_TIMEOUT, and one that sent part is told so.
// The server's own time to answer doesn't count, and the answer starts the
// time anew.
// Owner: the shared newcomers' deadline.
#[tokio::test(start_paused = true)]
async fn a_newcomer_has_its_time_to_send_each_request() {
    const TOO_LATE: &str = "HTTP/1.1 408 Request Timeout";
    for (before, sent, expected) in [
        (None, "", ""),
        (None, HALF, TOO_LATE),
        (None, HALF_BODY, TOO_LATE),
        (Some((Handler::Answers, REQUEST)), HALF, TOO_LATE),
        (Some((Handler::AnswersLate, REQUEST)), HALF, TOO_LATE),
        // hyper writes `100 Continue` first, which is not the answer.
        (Some((Handler::AnswersLate, EXPECTS)), HALF, TOO_LATE),
    ] {
        let handler = before.map_or(Handler::Answers, |(handler, _)| handler);
        let (mut client, _serving) = connect(handler).await;
        if let Some((_, request)) = before {
            client.write_all(request.as_bytes()).await.unwrap();
            answered(&mut client).await;
        }
        let start = Instant::now();
        client.write_all(sent.as_bytes()).await.unwrap();
        let mut read = String::new();
        timeout(TRIPWIRE, client.read_to_string(&mut read))
            .await
            .expect("the connection closes")
            .unwrap();
        assert_eq!(
            (read.lines().next().unwrap_or_default(), start.elapsed()),
            (expected, REQUEST_TIMEOUT),
            "{sent:?}, after {:?}",
            before.map(|(_, request)| request)
        );
    }
}

// Covers: a client that never reads its answer is closed after
// REQUEST_TIMEOUT, rather than held as one the server has yet to answer.
// Owner: the shared newcomers' deadline.
#[tokio::test(start_paused = true)]
async fn a_newcomer_that_reads_no_answer_is_closed() {
    let (mut client, mut server) = duplex(UNREAD);
    // Leaves no room for the answer, nor any of it.
    server.write_all(&[b'x'; UNREAD]).await.unwrap();
    let serving = serve(server, Handler::Answers).await;
    let start = Instant::now();
    client.write_all(REQUEST.as_bytes()).await.unwrap();
    timeout(TRIPWIRE, serving)
        .await
        .expect("the connection closes")
        .unwrap();
    assert_eq!(start.elapsed(), REQUEST_TIMEOUT);
}

// Covers: a connection that signed in stays open however long it is quiet,
// and may take its time over a later request, as an MCP host's may.
// Owner: the shared newcomers' deadline.
#[tokio::test(start_paused = true)]
async fn a_signed_in_connection_has_no_deadline() {
    let (mut client, _serving) = connect(Handler::SignsIn).await;
    client.write_all(REQUEST.as_bytes()).await.unwrap();
    answered(&mut client).await;
    let (first, rest) = REQUEST.split_at(HALF.len());
    for part in [first, rest] {
        tokio::time::sleep(REQUEST_TIMEOUT * 10).await;
        client.write_all(part.as_bytes()).await.unwrap();
    }
    answered(&mut client).await;
}
