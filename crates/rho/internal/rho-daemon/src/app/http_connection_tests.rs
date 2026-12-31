use std::{future::ready, time::Duration};

use bytes::Bytes;
use futures_util::{stream, StreamExt as _};
use http_body_util::{BodyExt, Full, StreamBody};
use hyper::{
    body::{Frame, Incoming},
    header::{self, HeaderValue},
    Request, Response,
};
use pretty_assertions::assert_eq;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::mpsc,
    task::JoinHandle,
    time::timeout,
};

use super::{serve, Body, HalfSent};
use crate::app::{http_newcomers::Newcomers, http_upgrade::Drain, server_log::ServerLog};

const CALL: &str = "POST /call HTTP/1.1\r\nhost: localhost\r\ncontent-length: 0\r\n\r\n";
/// A call whose answer is [`LARGE`].
const LARGE_CALL: &str = "POST /large HTTP/1.1\r\nhost: localhost\r\ncontent-length: 0\r\n\r\n";
/// A GET whose answer ends, as one for a path the server does not have.
const LOOKUP: &str = "GET /lookup HTTP/1.1\r\nhost: localhost\r\n\r\n";
/// Opens an event stream that ends, as a resumed one does once replayed.
const ENDED_EVENTS: &str = "GET /ended HTTP/1.1\r\nhost: localhost\r\n\r\n";
/// Opens an event stream that stays open.
const EVENTS: &str = "GET /events HTTP/1.1\r\nhost: localhost\r\n\r\n";

const ANSWER: &[u8] = b"answered";
/// What ends a whole response: each is sent in chunks, as rmcp answers a call.
const LAST_CHUNK: &[u8] = b"\r\n0\r\n\r\n";
/// More than a loopback connection's socket buffers hold (Linux grows them to
/// 4 MiB to send and 6 MiB to receive by default), so the server cannot
/// finish writing it until the client reads.
const LARGE: usize = 64 * 1024 * 1024;

/// Bounds a wait that only a failure lets run out.
const TRIPWIRE: Duration = Duration::from_secs(60);

/// A connection as a client reaches it and the server serves it.
struct Connected {
    client: TcpStream,
    server: Server,
    /// Hears of each response body hyper dropped.
    bodies_dropped: mpsc::UnboundedReceiver<()>,
}

/// The server's end: all a re-execution takes down with it.
struct Server {
    serving: JoinHandle<()>,
    /// Its socket, to see what has arrived.
    socket: std::net::TcpStream,
}

/// Reports the body that holds it dropped.
struct DropSignal(mpsc::UnboundedSender<()>);

impl Drop for DropSignal {
    fn drop(&mut self) {
        let _ = self.0.send(());
    }
}

impl Connected {
    /// Sends `request`, and returns once it waits in the server's socket.
    /// Holds the tests' single thread meanwhile, so the server reads nothing.
    async fn send(&mut self, request: &str) {
        self.client.write_all(request.as_bytes()).await.unwrap();
        if request.is_empty() {
            return;
        }
        let mut waiting = vec![0; request.len()];
        while !self
            .server
            .socket
            .peek(&mut waiting)
            .is_ok_and(|bytes| bytes == request.len())
        {
            std::thread::yield_now();
        }
    }
}

/// Connects a client that sent `sent`, which waits in the server's socket.
/// On the tests' single thread, the server has yet to run when this returns.
async fn connect(drain: &Drain, sent: &str) -> Connected {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let client = TcpStream::connect(listener.local_addr().unwrap())
        .await
        .unwrap();
    let (stream, peer) = listener.accept().await.unwrap();
    let stream = stream.into_std().unwrap();
    let socket = stream.try_clone().unwrap();
    let stream = TcpStream::from_std(stream).unwrap();
    let (dropped, bodies_dropped) = mpsc::unbounded_channel();
    let newcomer = Newcomers::new(ServerLog::Stderr("test")).admit(peer).await;
    let serving = tokio::spawn(serve(
        stream,
        newcomer,
        drain,
        HalfSent::Awaited,
        move |request, _progress| ready(answer(&request, DropSignal(dropped.clone()))),
    ));
    let mut connected = Connected {
        client,
        server: Server { serving, socket },
        bodies_dropped,
    };
    connected.send(sent).await;
    connected
}

fn answer(request: &Request<Incoming>, held: DropSignal) -> Response<Body> {
    let body: Body = match request.uri().path() {
        "/events" => {
            let event = Ok(Frame::data(Bytes::from_static(ANSWER)));
            let events = stream::iter([event]).chain(stream::pending());
            BodyExt::boxed(StreamBody::new(events))
        }
        "/large" => Full::new(Bytes::from(vec![b'x'; LARGE])).boxed(),
        _ => Full::new(Bytes::from_static(ANSWER)).boxed(),
    };
    // Hides the body's length too, so hyper sends it in chunks.
    let body = body.map_frame(move |frame| {
        let _held = &held;
        frame
    });
    let mut response = Response::new(body.boxed());
    if request.uri().path() != "/lookup" {
        response.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/event-stream"),
        );
    }
    response
}

/// Drains, then ends `server` where it stands, as a re-execution does.
/// Returns how many calls the drain left under way.
async fn upgrade(drain: &Drain, server: Server) -> usize {
    let left = drain.settle(TRIPWIRE).await;
    server.serving.abort();
    drop(server.socket);
    left
}

/// Whether `client` reads a whole response before the connection ends,
/// however it ends.
async fn reads_whole_response(client: &mut TcpStream) -> bool {
    let mut read = Vec::new();
    let _ = client.read_to_end(&mut read).await;
    read.ends_with(LAST_CHUNK)
}

// Covers: an upgrade that begins once hyper dropped a finished call's body,
// but before it wrote the response's end, still delivers all of it.
// Owner: http_connection's drain.
#[tokio::test]
async fn an_upgrade_waits_for_a_finished_calls_response_to_flush() {
    let drain = Drain::new();
    let mut connected = connect(&drain, LARGE_CALL).await;
    connected.bodies_dropped.recv().await.unwrap();

    let (left, whole) = tokio::join!(
        upgrade(&drain, connected.server),
        reads_whole_response(&mut connected.client)
    );

    assert_eq!((left, whole), (0, true));
}

// Covers: an upgrade answers a call that reached an accepted connection
// before draining began, though the server had read none of it yet, on a new
// connection and on one whose last request was a GET.
// Owner: http_connection's drain.
#[tokio::test]
async fn an_upgrade_answers_a_call_it_had_yet_to_read() {
    for served in [None, Some(LOOKUP)] {
        let drain = Drain::new();
        let mut connected = connect(&drain, served.unwrap_or(CALL)).await;
        if served.is_some() {
            let mut read = Vec::new();
            while !read.ends_with(LAST_CHUNK) {
                assert_ne!(connected.client.read_buf(&mut read).await.unwrap(), 0);
            }
            connected.send(CALL).await;
        }

        let (left, whole) = tokio::join!(
            upgrade(&drain, connected.server),
            reads_whole_response(&mut connected.client)
        );

        assert_eq!((left, whole), (0, true), "served {served:?} before");
    }
}

// Covers: a connection, which no upgrade waits for once it carried an event
// stream, closes as the stream ends, so no call follows on it to be lost.
// Owner: http_connection's drain.
#[tokio::test]
async fn a_connection_closes_with_its_event_stream() {
    let drain = Drain::new();
    let mut connected = connect(&drain, ENDED_EVENTS).await;

    // Reads until the server closes the connection.
    let whole = timeout(TRIPWIRE, reads_whole_response(&mut connected.client)).await;

    assert_eq!(whole, Ok(true));
}

// Covers: an upgrade waits neither for a host's event stream, which stays
// open as long as the host keeps it, nor for a connection with no request.
// Owner: http_connection's drain.
#[tokio::test]
async fn an_upgrade_does_not_wait_for_an_event_stream_or_an_idle_connection() {
    for sent in [EVENTS, ""] {
        let drain = Drain::new();
        let connected = connect(&drain, sent).await;

        let left = upgrade(&drain, connected.server).await;

        assert_eq!(left, 0, "sent {sent:?}");
    }
}

// Covers: where the process goes on without the server, a host's event stream,
// which a drain leaves open, ends once the server is over.
// Owner: http_connection's drain.
#[tokio::test]
async fn an_event_stream_ends_with_a_server_its_process_outlives() {
    let drain = Drain::new();
    let mut connected = connect(&drain, EVENTS).await;
    timeout(TRIPWIRE, connected.client.read_exact(&mut [0; 1]))
        .await
        .expect("the stream opened")
        .unwrap();
    assert_eq!(drain.settle(TRIPWIRE).await, 0);

    drain.over.cancel();

    timeout(TRIPWIRE, connected.server.serving)
        .await
        .expect("the connection ended")
        .unwrap();
}
