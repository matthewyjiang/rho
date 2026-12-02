//! Connecting through a proxy of the user's own, such as a corporate one,
//! where the network allows no direct connections: an HTTP proxy's
//! `CONNECT`, or a SOCKS5 proxy's. The proxy looks the destination up.

use super::{Destination, Host};
use std::io;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// A proxy to connect through. It is never given credentials: rho's proxy,
/// which other accounts on the machine can reach, would lend them out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Upstream {
    /// An HTTP proxy, asked to `CONNECT`.
    Http {
        /// The proxy's `host:port`.
        address: String,
    },
    /// A SOCKS5 proxy.
    Socks5 {
        /// The proxy's `host:port`.
        address: String,
    },
}

impl Upstream {
    pub fn address(&self) -> &str {
        match self {
            Self::Http { address } | Self::Socks5 { address } => address,
        }
    }

    /// Opens a connection to `destination` through this proxy. A proxy that
    /// refuses it gives an error of kind
    /// [`io::ErrorKind::PermissionDenied`].
    pub async fn connect(&self, destination: &Destination) -> io::Result<TcpStream> {
        // The proxy's own addresses are raced too, so one it cannot be
        // reached at does not hold up every connection through it.
        let addresses: Vec<_> = tokio::net::lookup_host(self.address()).await?.collect();
        let mut stream = super::connect_first(&addresses).await?;
        match self {
            Self::Http { .. } => http_connect(&mut stream, destination).await?,
            Self::Socks5 { .. } => socks5_connect(&mut stream, destination).await?,
        }
        Ok(stream)
    }
}

/// How long an HTTP proxy's answer to `CONNECT` may be, up to the blank line
/// that ends its headers: the 8 KiB that hyper-util 0.1.21's tunnel reads,
/// which reqwest uses for rho's own requests through the same proxies.
const CONNECT_ANSWER_LIMIT: usize = 8 * 1024;

async fn http_connect(stream: &mut TcpStream, destination: &Destination) -> io::Result<()> {
    let target = match &destination.host {
        Host::Ip(std::net::IpAddr::V6(ip)) => format!("[{ip}]:{}", destination.port),
        host => format!("{host}:{}", destination.port),
    };
    let request = format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n\r\n");
    stream.write_all(request.as_bytes()).await?;
    // Read a byte at a time, so nothing past the headers, which belongs to
    // the tunnel, is consumed.
    let mut answer = Vec::new();
    while !answer.ends_with(b"\r\n\r\n") {
        if answer.len() == CONNECT_ANSWER_LIMIT {
            return Err(io::Error::other(format!(
                "the proxy's answer to CONNECT ran past {CONNECT_ANSWER_LIMIT} bytes (CONNECT_ANSWER_LIMIT)"
            )));
        }
        answer.push(stream.read_u8().await?);
    }
    let answer = String::from_utf8_lossy(&answer);
    let status_line = answer.lines().next().unwrap_or_default();
    match status_line.split_whitespace().nth(1) {
        Some(status) if status.starts_with('2') => Ok(()),
        Some("403" | "407") => Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("the proxy refused the connection: {status_line}"),
        )),
        _ => Err(io::Error::other(format!(
            "the proxy did not connect: {status_line}"
        ))),
    }
}

const NO_AUTHENTICATION: u8 = 0;

async fn socks5_connect(stream: &mut TcpStream, destination: &Destination) -> io::Result<()> {
    stream
        .write_all(&[super::VERSION, 1, NO_AUTHENTICATION])
        .await?;
    let [_version, method] = read_array(stream).await?;
    if method != NO_AUTHENTICATION {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "the SOCKS5 proxy wants a user name and password, which rho's browser does not send",
        ));
    }
    let mut request = vec![super::VERSION, super::CONNECT, 0];
    match &destination.host {
        Host::Ip(std::net::IpAddr::V4(ip)) => {
            request.push(1);
            request.extend_from_slice(&ip.octets());
        }
        Host::Ip(std::net::IpAddr::V6(ip)) => {
            request.push(4);
            request.extend_from_slice(&ip.octets());
        }
        Host::Name(name) => {
            let length = u8::try_from(name.len()).map_err(|_| {
                io::Error::new(io::ErrorKind::InvalidInput, "a host name over 255 bytes")
            })?;
            request.push(3);
            request.push(length);
            request.extend_from_slice(name.as_bytes());
        }
    }
    request.extend_from_slice(&destination.port.to_be_bytes());
    stream.write_all(&request).await?;
    let [_version, reply, _reserved, address_type] = read_array(stream).await?;
    // The address the proxy bound, which nothing here needs.
    let bound = match address_type {
        1 => 4,
        4 => 16,
        3 => usize::from(stream.read_u8().await?),
        _ => return Err(io::ErrorKind::InvalidData.into()),
    };
    let mut skipped = vec![0; bound + 2];
    stream.read_exact(&mut skipped).await?;
    match reply {
        0 => Ok(()),
        2 => Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "the SOCKS5 proxy does not allow the connection",
        )),
        5 => Err(io::ErrorKind::ConnectionRefused.into()),
        code => Err(io::Error::other(format!(
            "the SOCKS5 proxy did not connect (reply {code})"
        ))),
    }
}

async fn read_array<const N: usize>(stream: &mut TcpStream) -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    stream.read_exact(&mut bytes).await?;
    Ok(bytes)
}
