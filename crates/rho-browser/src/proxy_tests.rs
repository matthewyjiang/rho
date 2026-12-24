use super::upstream::Upstream;
use super::*;
use pretty_assertions::assert_eq;
use tokio::sync::mpsc;

/// A server on loopback that echoes what it reads.
async fn echo() -> SocketAddr {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let (mut read, mut write) = stream.split();
                let _ = tokio::io::copy(&mut read, &mut write).await;
            });
        }
    });
    address
}

/// A proxy whose connections go to `to`, or fail with `refusal`, and that
/// reports each destination it was asked for.
async fn proxy(
    to: SocketAddr,
    refusal: Option<io::ErrorKind>,
) -> (Proxy, mpsc::UnboundedReceiver<Destination>) {
    let (asked, destinations) = mpsc::unbounded_channel();
    let connect: Connect = Arc::new(move |destination| {
        let asked = asked.clone();
        Box::pin(async move {
            let _ = asked.send(destination);
            match refusal {
                Some(kind) => Err(kind.into()),
                None => TcpStream::connect(to).await,
            }
        })
    });
    (Proxy::start(connect).await.unwrap(), destinations)
}

/// Sends a SOCKS5 greeting and `request`, returning the reply's code and
/// the stream.
async fn ask(proxy: &Proxy, request: &[u8]) -> (u8, TcpStream) {
    let mut client = TcpStream::connect(proxy.address()).await.unwrap();
    client.write_all(&[5, 1, 0]).await.unwrap();
    let mut method = [0; 2];
    client.read_exact(&mut method).await.unwrap();
    assert_eq!(method, [5, 0]);
    client.write_all(request).await.unwrap();
    let mut reply = [0; 10];
    client.read_exact(&mut reply).await.unwrap();
    (reply[1], client)
}

async fn round_trip(stream: &mut TcpStream) -> Vec<u8> {
    stream.write_all(b"ping").await.unwrap();
    let mut answer = vec![0; 4];
    stream.read_exact(&mut answer).await.unwrap();
    answer
}

// Covers: a CONNECT for a name, an IPv4 or an IPv6 address reaches the
// caller's Connect as that destination, and the tunnel carries bytes both
// ways.
// Owner: SOCKS5 server
#[tokio::test]
async fn serves_connect_requests_for_names_and_addresses() {
    let upstream = echo().await;
    let mut v6 = vec![5, 1, 0, 4];
    v6.extend_from_slice(&Ipv6Addr::LOCALHOST.octets());
    v6.extend_from_slice(&443u16.to_be_bytes());
    let cases = [
        (
            [&[5, 1, 0, 3, 11][..], b"example.com", &80u16.to_be_bytes()].concat(),
            Host::Name("example.com".to_owned()),
            80,
        ),
        (
            vec![5, 1, 0, 1, 10, 0, 0, 5, 0x1f, 0x90],
            Host::Ip("10.0.0.5".parse().unwrap()),
            8080,
        ),
        (v6, Host::Ip(IpAddr::V6(Ipv6Addr::LOCALHOST)), 443),
    ];
    for (request, host, port) in cases {
        let (proxy, mut destinations) = proxy(upstream, None).await;
        let (reply, mut client) = ask(&proxy, &request).await;
        assert_eq!(reply, Reply::Succeeded as u8);
        assert_eq!(round_trip(&mut client).await, b"ping");
        assert_eq!(destinations.recv().await, Some(Destination { host, port }));
    }
}

// Covers: why a connection was not made reaches the browser as the SOCKS5
// reply for it, and requests the server does not serve are refused with
// their own codes.
// Owner: SOCKS5 server
#[tokio::test]
async fn refusals_reach_the_browser_as_socks_replies() {
    let upstream = echo().await;
    let connect_to_example = [&[5, 1, 0, 3, 11][..], b"example.com", &[0, 80]].concat();
    let cases = [
        (
            Some(io::ErrorKind::PermissionDenied),
            connect_to_example.clone(),
            Reply::NotAllowed,
        ),
        (
            Some(io::ErrorKind::ConnectionRefused),
            connect_to_example.clone(),
            Reply::ConnectionRefused,
        ),
        (
            Some(io::ErrorKind::NotFound),
            connect_to_example.clone(),
            Reply::GeneralFailure,
        ),
        // BIND, which Chrome never asks for.
        (
            None,
            vec![5, 2, 0, 1, 127, 0, 0, 1, 0, 80],
            Reply::CommandNotSupported,
        ),
        (None, vec![5, 1, 0, 9], Reply::AddressTypeNotSupported),
    ];
    for (refusal, request, expected) in cases {
        let (proxy, _destinations) = proxy(upstream, refusal).await;
        let (reply, _client) = ask(&proxy, &request).await;
        assert_eq!(reply, expected as u8, "{request:?}");
    }
}

/// An HTTP proxy that answers the first CONNECT with `status`, sends the
/// request it read, and then echoes.
async fn http_proxy(status: &'static str) -> (String, mpsc::UnboundedReceiver<String>) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let (read, requests) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();
        while !request.ends_with(b"\r\n\r\n") {
            request.push(stream.read_u8().await.unwrap());
        }
        let _ = read.send(String::from_utf8(request).unwrap());
        stream
            .write_all(format!("HTTP/1.1 {status}\r\nVia: test\r\n\r\n").as_bytes())
            .await
            .unwrap();
        let (mut read, mut write) = stream.split();
        let _ = tokio::io::copy(&mut read, &mut write).await;
    });
    (address, requests)
}

// Covers: an HTTP proxy is asked to CONNECT to the destination, an IPv6
// address in brackets, and its refusal reads as one; the tunnel starts
// right after the proxy's headers.
// Owner: upstream proxy client (HTTP)
#[tokio::test]
async fn connects_through_an_http_proxy() {
    let to = Destination {
        host: Host::Name("example.com".to_owned()),
        port: 443,
    };
    let to_v6 = Destination {
        host: Host::Ip("::1".parse().unwrap()),
        port: 8080,
    };
    let cases = [
        (
            "200 Connection established",
            &to,
            "CONNECT example.com:443 HTTP/1.1\r\nHost: example.com:443\r\n\r\n",
            Ok(()),
        ),
        (
            "200 OK",
            &to_v6,
            "CONNECT [::1]:8080 HTTP/1.1\r\nHost: [::1]:8080\r\n\r\n",
            Ok(()),
        ),
        (
            "407 Proxy Authentication Required",
            &to,
            "CONNECT example.com:443 HTTP/1.1\r\nHost: example.com:443\r\n\r\n",
            Err(io::ErrorKind::PermissionDenied),
        ),
        (
            "502 Bad Gateway",
            &to,
            "CONNECT example.com:443 HTTP/1.1\r\nHost: example.com:443\r\n\r\n",
            Err(io::ErrorKind::Other),
        ),
    ];
    for (status, destination, request, expected) in cases {
        let (address, mut requests) = http_proxy(status).await;
        let upstream = Upstream::Http { address };
        let connected = upstream.connect(destination).await;
        assert_eq!(requests.recv().await.as_deref(), Some(request));
        match connected {
            Ok(mut stream) => {
                assert_eq!(expected, Ok(()), "{status}");
                assert_eq!(round_trip(&mut stream).await, b"ping");
            }
            Err(error) => assert_eq!(Err(error.kind()), expected, "{status}"),
        }
    }
}

// Covers: a SOCKS5 proxy is asked to connect to the destination by name,
// so it does the lookup, and the tunnel carries bytes; rho's own server
// stands in for the user's proxy.
// Owner: upstream proxy client (SOCKS5)
#[tokio::test]
async fn connects_through_a_socks5_proxy() {
    let (proxy, mut destinations) = proxy(echo().await, None).await;
    let upstream = Upstream::Socks5 {
        address: proxy.address().to_string(),
    };
    let to = Destination {
        host: Host::Name("example.com".to_owned()),
        port: 443,
    };
    let mut stream = upstream.connect(&to).await.unwrap();
    assert_eq!(round_trip(&mut stream).await, b"ping");
    assert_eq!(destinations.recv().await, Some(to));
}

// Covers: a SOCKS5 proxy that wants a password refuses the connection,
// as rho sends no credentials, rather than being sent a request.
// Owner: upstream proxy client (SOCKS5)
#[tokio::test]
async fn a_socks5_proxy_that_wants_a_password_refuses() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut greeting = [0; 3];
        stream.read_exact(&mut greeting).await.unwrap();
        stream.write_all(&[5, 2]).await.unwrap();
        let mut rest = Vec::new();
        stream.read_to_end(&mut rest).await.unwrap();
        (greeting, rest)
    });
    let to = Destination {
        host: Host::Name("example.com".to_owned()),
        port: 443,
    };
    let connected = Upstream::Socks5 { address }
        .connect(&to)
        .await
        .map(drop)
        .map_err(|error| error.kind());
    assert_eq!(
        (connected, server.await.unwrap()),
        (Err(io::ErrorKind::PermissionDenied), ([5, 1, 0], vec![]))
    );
}

// Covers: addresses are tried with IPv6 and IPv4 alternating, starting
// with the resolver's first family, so one family that does not answer
// cannot hold up the other.
// Owner: connection racing (RFC 8305)
#[test]
fn addresses_alternate_between_families() {
    let a = |text: &str| text.parse::<SocketAddr>().unwrap();
    let cases = [
        (
            vec![
                a("[::1]:80"),
                a("[::2]:80"),
                a("1.0.0.1:80"),
                a("1.0.0.2:80"),
            ],
            vec![
                a("[::1]:80"),
                a("1.0.0.1:80"),
                a("[::2]:80"),
                a("1.0.0.2:80"),
            ],
        ),
        (
            vec![
                a("1.0.0.1:80"),
                a("1.0.0.2:80"),
                a("1.0.0.3:80"),
                a("[::1]:80"),
            ],
            vec![
                a("1.0.0.1:80"),
                a("[::1]:80"),
                a("1.0.0.2:80"),
                a("1.0.0.3:80"),
            ],
        ),
        (vec![], vec![]),
    ];
    for (addresses, expected) in cases {
        assert_eq!(interleaved(&addresses), expected);
    }
}

// Covers: an address that never answers gives way to the next after the
// attempt delay, one that fails gives way at once, and when every address
// fails the last failure is returned.
// Owner: connection racing (RFC 8305)
#[tokio::test(start_paused = true)]
async fn each_address_gets_its_turn() {
    let a = |text: &str| text.parse::<SocketAddr>().unwrap();
    let (silent, refusing, answering) = (a("10.0.0.1:80"), a("10.0.0.2:80"), a("10.0.0.3:80"));
    let attempt = move |address: SocketAddr| async move {
        if address == silent {
            std::future::pending::<()>().await;
        }
        if address == refusing {
            return Err(io::Error::from(io::ErrorKind::ConnectionRefused));
        }
        Ok(address)
    };
    let cases = [
        (vec![silent, answering], Ok(answering), ATTEMPT_DELAY),
        (vec![refusing, answering], Ok(answering), Duration::ZERO),
        (
            vec![refusing, refusing],
            Err(io::ErrorKind::ConnectionRefused),
            Duration::ZERO,
        ),
    ];
    for (addresses, expected, waited) in cases {
        let started = tokio::time::Instant::now();
        let connected = race(&addresses, attempt)
            .await
            .map_err(|error| error.kind());
        // timing-ok: start_paused clock; elapsed is the virtual attempt delay
        assert_eq!(
            (connected, started.elapsed()),
            (expected, waited),
            "{addresses:?}"
        );
    }
}

// Covers: a connection the browser gave up on, by closing its side before
// the reply, stops being attempted, so a host that never answers does not
// hold the attempt until TCP gives up.
// Owner: SOCKS5 server
#[tokio::test]
async fn an_abandoned_request_stops_its_attempt() {
    let (attempting, attempted) = tokio::sync::oneshot::channel::<()>();
    let attempting = Arc::new(std::sync::Mutex::new(Some(attempting)));
    let connect: Connect = Arc::new(move |_| {
        // Held by the attempt, which never ends on its own, so the
        // receiver hears only when the attempt is dropped.
        let held = attempting.lock().unwrap().take();
        Box::pin(async move {
            let _held = held;
            std::future::pending::<io::Result<TcpStream>>().await
        })
    });
    let proxy = Proxy::start(connect).await.unwrap();
    let mut client = TcpStream::connect(proxy.address()).await.unwrap();
    client.write_all(&[5, 1, 0]).await.unwrap();
    client.read_exact(&mut [0; 2]).await.unwrap();
    client
        .write_all(&[5, 1, 0, 1, 192, 0, 2, 1, 0, 80])
        .await
        .unwrap();

    drop(client);

    // The sender is dropped with the attempt, never sent on. Without the
    // drop the attempt would wait forever.
    let dropped = tokio::time::timeout(Duration::from_secs(10), attempted).await;
    assert_eq!(dropped.map(|sent| sent.ok()), Ok(None));
}
