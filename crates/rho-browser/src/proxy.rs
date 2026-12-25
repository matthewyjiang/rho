//! A SOCKS5 server on loopback through which the browser makes every
//! connection, so the caller, not Chrome, looks each host name up and
//! decides where to connect.
//!
//! Chrome hands a SOCKS5 proxy the host name of each connection rather than
//! an address (chrome-headless-shell 158 sent every name, and every IP
//! literal, as a domain), and does not look the name up itself. The
//! caller's [`Connect`] then does the only lookup: an address it vetted is
//! the address the browser reaches, which a name whose DNS answer changes
//! between two lookups cannot get around. [`Proxy::switches`] also routes
//! loopback and link-local addresses through it, which Chrome would
//! otherwise reach directly, and keeps WebRTC from sending UDP around it.
//! QUIC is not used through a SOCKS proxy.
//!
//! Only `CONNECT` is served, without authentication, which Chrome does not
//! offer for SOCKS. The server listens on 127.0.0.1 at a port the system
//! picks for each launch.

use std::future::Future;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::AbortHandle;

pub mod upstream;

/// Where the browser asked to connect.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Destination {
    pub host: Host,
    pub port: u16,
}

/// A destination's host, as the browser named it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Host {
    /// A host name, or an IP literal Chrome sent as one, still to be looked
    /// up or parsed.
    Name(String),
    Ip(IpAddr),
}

impl std::fmt::Display for Host {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Name(name) => f.write_str(name),
            Self::Ip(ip) => write!(f, "{ip}"),
        }
    }
}

/// Opens the connection the browser asked for, or refuses it. An error of
/// kind [`io::ErrorKind::PermissionDenied`] tells the browser the connection
/// is not allowed; any other, that it failed.
pub type Connect = Arc<
    dyn Fn(Destination) -> Pin<Box<dyn Future<Output = io::Result<TcpStream>> + Send>>
        + Send
        + Sync,
>;

/// How long a client may take to send its whole SOCKS request. Chrome sends
/// it as soon as it connects, over loopback, so a client still silent after
/// this is not Chrome.
const REQUEST_LIMIT: Duration = Duration::from_secs(10);

/// How long the proxy waits after failing to accept a connection for a
/// reason other than the client's, the second axum 0.8 waits too.
const ACCEPT_PAUSE: Duration = Duration::from_secs(1);

fn is_connection_error(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::ConnectionRefused
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::ConnectionReset
    )
}

/// A running proxy. Dropping it stops accepting connections; those already
/// made end when either side closes.
#[derive(Debug)]
pub struct Proxy {
    address: SocketAddr,
    accept: AbortHandle,
}

impl Drop for Proxy {
    fn drop(&mut self) {
        self.accept.abort();
    }
}

impl Proxy {
    /// Starts a proxy on 127.0.0.1 that opens each connection with
    /// `connect`.
    pub async fn start(connect: Connect) -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let address = listener.local_addr()?;
        let accept = tokio::spawn(async move {
            loop {
                match listener.accept().await {
                    Ok((client, _)) => {
                        tokio::spawn(serve(client, Arc::clone(&connect)));
                    }
                    // A client that gave up before it was accepted.
                    Err(error) if is_connection_error(&error) => {}
                    // Such as running out of file descriptors, where
                    // accepting again at once would only spin.
                    Err(error) => {
                        tracing::warn!(%error, "the browser's proxy could not accept a connection");
                        tokio::time::sleep(ACCEPT_PAUSE).await;
                    }
                }
            }
        })
        .abort_handle();
        Ok(Self { address, accept })
    }

    pub fn address(&self) -> SocketAddr {
        self.address
    }

    /// The switches that send all of a browser's connections through this
    /// proxy.
    pub fn switches(&self) -> Vec<String> {
        vec![
            format!("--proxy-server=socks5://{}", self.address),
            // Chrome connects to loopback and link-local addresses directly
            // unless told otherwise.
            "--proxy-bypass-list=<-loopback>".to_owned(),
            "--force-webrtc-ip-handling-policy=disable_non_proxied_udp".to_owned(),
        ]
    }
}

/// How long a connection attempt to one address runs before the next
/// address gets one too: the Connection Attempt Delay RFC 8305 recommends.
/// TCP connects to real sites took 7-11 ms at the median and 66 ms at the
/// most here (61 connects), so a healthy first attempt is never raced.
const ATTEMPT_DELAY: Duration = Duration::from_millis(250);

/// Connects to the first of `addresses` that answers, as RFC 8305's Happy
/// Eyeballs does: one attempt at a time, in the resolver's order with IPv6
/// and IPv4 alternating, starting the next once one fails or has gone
/// [`ATTEMPT_DELAY`] without an answer, and keeping the earlier ones going.
/// A host whose IPv6 route silently drops packets so connects over IPv4
/// within a fraction of a second, as Chrome would, rather than after the
/// minutes TCP takes to give up.
pub async fn connect_first(addresses: &[SocketAddr]) -> io::Result<TcpStream> {
    race(addresses, TcpStream::connect).await
}

/// [`connect_first`] with `attempt` making each attempt, such as one that
/// asks a proxy for the address.
pub async fn race<T, F, A>(addresses: &[SocketAddr], attempt: A) -> io::Result<T>
where
    T: Send + 'static,
    F: Future<Output = io::Result<T>> + Send + 'static,
    A: Fn(SocketAddr) -> F,
{
    let mut waiting = interleaved(addresses).into_iter();
    let mut attempts = tokio::task::JoinSet::new();
    let mut failure = io::Error::new(io::ErrorKind::NotFound, "no addresses to connect to");
    loop {
        match waiting.next() {
            Some(address) => {
                attempts.spawn(attempt(address));
            }
            None if attempts.is_empty() => return Err(failure),
            None => {}
        }
        let more = waiting.len() > 0;
        tokio::select! {
            attempt = attempts.join_next() => match attempt {
                Some(Ok(Ok(stream))) => return Ok(stream),
                Some(Ok(Err(error))) => failure = error,
                // Only a panic in an attempt ends it otherwise.
                Some(Err(_)) => {}
                None if more => {}
                None => return Err(failure),
            },
            () = tokio::time::sleep(ATTEMPT_DELAY), if more => {}
        }
    }
}

/// `addresses` alternating between families, starting with the family of
/// the first.
fn interleaved(addresses: &[SocketAddr]) -> Vec<SocketAddr> {
    let first_is_v6 = addresses.first().is_some_and(SocketAddr::is_ipv6);
    let (mut first, mut second): (Vec<SocketAddr>, Vec<SocketAddr>) = addresses
        .iter()
        .partition(|address| address.is_ipv6() == first_is_v6);
    first.reverse();
    second.reverse();
    let mut ordered = Vec::with_capacity(addresses.len());
    while !first.is_empty() || !second.is_empty() {
        ordered.extend(first.pop());
        ordered.extend(second.pop());
    }
    ordered
}

const VERSION: u8 = 5;
const NO_AUTHENTICATION: u8 = 0;
const NO_ACCEPTABLE_METHOD: u8 = 0xff;
const CONNECT: u8 = 1;

/// The SOCKS5 reply codes this server sends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
enum Reply {
    Succeeded = 0,
    GeneralFailure = 1,
    NotAllowed = 2,
    ConnectionRefused = 5,
    CommandNotSupported = 7,
    AddressTypeNotSupported = 8,
}

impl Reply {
    fn of(error: &io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::PermissionDenied => Self::NotAllowed,
            io::ErrorKind::ConnectionRefused => Self::ConnectionRefused,
            _ => Self::GeneralFailure,
        }
    }
}

async fn serve(mut client: TcpStream, connect: Connect) {
    let request = tokio::time::timeout(REQUEST_LIMIT, read_request(&mut client)).await;
    let destination = match request {
        Ok(Ok(Ok(destination))) => destination,
        Ok(Ok(Err(reply))) => {
            let _ = send_reply(&mut client, reply).await;
            return;
        }
        // A client that did not speak SOCKS5, or went silent.
        Ok(Err(_)) | Err(_) => return,
    };
    // Chrome sends nothing until it has the reply, so anything readable
    // means it gave up, as on a page it navigated away from: the attempt,
    // which may be waiting on a host that never answers, is dropped.
    let mut early = [0; 1];
    let connected = tokio::select! {
        connected = connect(destination.clone()) => connected,
        _ = client.peek(&mut early) => return,
    };
    let mut upstream = match connected {
        Ok(upstream) => upstream,
        Err(error) => {
            tracing::debug!(host = %destination.host, port = destination.port, %error, "the browser's connection was not made");
            let _ = send_reply(&mut client, Reply::of(&error)).await;
            return;
        }
    };
    if send_reply(&mut client, Reply::Succeeded).await.is_ok() {
        send_at_once(&client, "browser");
        send_at_once(&upstream, "site");
        let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
    }
}

/// Turns Nagle's algorithm off for one side of a tunnel. With it, the last
/// short piece of a response waits until the browser acknowledges what came
/// before, which it delays by about 40 ms on Linux; the end of a request can
/// wait for the site in the same way. That costs more than the few packets
/// it could save. The handshakes before the tunnel take turns, so nothing
/// waits there.
fn send_at_once(stream: &TcpStream, side: &'static str) {
    if let Err(error) = stream.set_nodelay(true) {
        tracing::debug!(%error, side, "could not turn Nagle's algorithm off for a connection of the browser's proxy");
    }
}

/// Reads the client's greeting and request: the destination, or the reply
/// that refuses a request this server does not serve.
async fn read_request(client: &mut TcpStream) -> io::Result<Result<Destination, Reply>> {
    let [version, methods] = read_array(client).await?;
    if version != VERSION {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut offered = vec![0; usize::from(methods)];
    client.read_exact(&mut offered).await?;
    if !offered.contains(&NO_AUTHENTICATION) {
        client.write_all(&[VERSION, NO_ACCEPTABLE_METHOD]).await?;
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    client.write_all(&[VERSION, NO_AUTHENTICATION]).await?;
    let [version, command, _reserved, address_type] = read_array(client).await?;
    if version != VERSION {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let host = match address_type {
        1 => Host::Ip(IpAddr::V4(Ipv4Addr::from(read_array::<4>(client).await?))),
        4 => Host::Ip(IpAddr::V6(Ipv6Addr::from(read_array::<16>(client).await?))),
        3 => {
            let [length] = read_array(client).await?;
            let mut name = vec![0; usize::from(length)];
            client.read_exact(&mut name).await?;
            match String::from_utf8(name) {
                Ok(name) => Host::Name(name),
                Err(_) => return Ok(Err(Reply::AddressTypeNotSupported)),
            }
        }
        _ => return Ok(Err(Reply::AddressTypeNotSupported)),
    };
    let port = u16::from_be_bytes(read_array(client).await?);
    if command != CONNECT {
        return Ok(Err(Reply::CommandNotSupported));
    }
    Ok(Ok(Destination { host, port }))
}

async fn read_array<const N: usize>(client: &mut TcpStream) -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    client.read_exact(&mut bytes).await?;
    Ok(bytes)
}

/// Sends `reply` with an unspecified bound address, which Chrome ignores.
async fn send_reply(client: &mut TcpStream, reply: Reply) -> io::Result<()> {
    client
        .write_all(&[VERSION, reply as u8, 0, 1, 0, 0, 0, 0, 0, 0])
        .await
}

#[cfg(test)]
#[path = "proxy_tests.rs"]
mod tests;
