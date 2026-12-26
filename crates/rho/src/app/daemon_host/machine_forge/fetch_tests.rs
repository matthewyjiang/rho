use std::sync::{Arc, Mutex};

use pretty_assertions::assert_eq;
use rho_protocol::methods::{HostPath, HostStreamEnd};
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::{TcpListener, TcpStream},
};

use super::*;
use crate::app::daemon_host::machine_test_support::*;
#[cfg(unix)]
use crate::executable::write_program;

/// A request the test server got: the host it named, without its port,
/// what it asked for, and the `Authorization` it sent.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Asked {
    host: String,
    target: String,
    authorization: Option<String>,
}

impl Asked {
    fn new(host: &str, target: &str, authorization: Option<&str>) -> Self {
        Self {
            host: host.to_owned(),
            target: target.to_owned(),
            authorization: authorization.map(str::to_owned),
        }
    }
}

/// What the test server answers a request with, given its port.
type Answer = dyn Fn(&Asked, u16) -> Vec<u8> + Send + Sync;

/// An HTTP/1.1 server on this machine, until the test ends.
struct Server {
    port: u16,
    asked: Arc<Mutex<Vec<Asked>>>,
}

impl Server {
    /// Each request it got, in order.
    fn asked(&self) -> Vec<Asked> {
        self.asked.lock().unwrap().clone()
    }
}

/// Starts a [`Server`] answering each request with `answer`'s bytes, then
/// keeping the connection for the next one until the client closes it, or
/// closing it after an answer that says `Connection: close`. An empty
/// answer leaves the client waiting.
async fn serve(answer: impl Fn(&Asked, u16) -> Vec<u8> + Send + Sync + 'static) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let asked = Arc::new(Mutex::new(Vec::new()));
    let answer: Arc<Answer> = Arc::new(answer);
    let seen = Arc::clone(&asked);
    tokio::spawn(async move {
        loop {
            let Ok((socket, _)) = listener.accept().await else {
                return;
            };
            tokio::spawn(answer_each(
                socket,
                port,
                Arc::clone(&answer),
                Arc::clone(&seen),
            ));
        }
    });
    Server { port, asked }
}

/// Answers each request on `socket`, as [`serve`] says.
async fn answer_each(
    mut socket: TcpStream,
    port: u16,
    answer: Arc<Answer>,
    seen: Arc<Mutex<Vec<Asked>>>,
) {
    let mut buffer = Vec::new();
    loop {
        let end = loop {
            if let Some(end) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
                break end;
            }
            let mut read = [0; 4096];
            match socket.read(&mut read).await {
                Ok(0) | Err(_) => return,
                Ok(count) => buffer.extend_from_slice(&read[..count]),
            }
        };
        let head = String::from_utf8_lossy(&buffer[..end]).into_owned();
        buffer.drain(..end + 4);
        let mut lines = head.split("\r\n");
        // `GET /picture HTTP/1.1`, then its headers.
        let target = lines.next().unwrap().split(' ').nth(1).unwrap();
        let mut asked = Asked::new("", target, None);
        for (name, value) in lines.filter_map(|line| line.split_once(':')) {
            let value = value.trim();
            match name.to_ascii_lowercase().as_str() {
                "host" => asked.host = value.split(':').next().unwrap().to_owned(),
                "authorization" => asked.authorization = Some(value.to_owned()),
                _ => {}
            }
        }
        seen.lock().unwrap().push(asked.clone());
        let response = answer(&asked, port);
        if socket.write_all(&response).await.is_err() {
            return;
        }
        if String::from_utf8_lossy(&response).contains("Connection: close") {
            let _ = socket.shutdown().await;
            return;
        }
    }
}

/// A 200 carrying `body`, which it says the length of.
fn picture(body: &[u8]) -> Vec<u8> {
    let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", body.len());
    [head.as_bytes(), body].concat()
}

/// A 200 carrying `body`, which it doesn't say the length of: it ends
/// when the server closes the connection.
fn unsized_picture(body: &[u8]) -> Vec<u8> {
    [
        b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n".as_slice(),
        body,
    ]
    .concat()
}

/// A redirect to `location`.
fn moved(location: &str) -> Vec<u8> {
    format!("HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\n\r\n").into_bytes()
}

fn not_found() -> Vec<u8> {
    b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n".to_vec()
}

/// The web a test's server plays, on `port`: http, with `forge.test`, a
/// host under it and one of GitHub's image hosts all found on this
/// machine, within `deadline`.
fn web(port: u16, deadline: Duration) -> Web {
    let here = SocketAddr::from(([127, 0, 0, 1], 0));
    let hosts = [
        "forge.test",
        "img.forge.test",
        "x.githubusercontent.com",
        DISCORD_CDN,
    ];
    Web {
        scheme: "http",
        port: Some(port),
        deadline,
        resolve: hosts.map(|host| (host.to_owned(), here)).to_vec(),
        client: OnceCell::new(),
    }
}

/// Tripwire for a wait on the loopback server, which answers at once.
const TEST_BUDGET: Duration = Duration::from_secs(10);

/// Fetches `url` for the forge `forge.test` on `machine`, signed in with
/// `gh`, up to `max_bytes`.
async fn fetch_on(
    machine: &Machine,
    caller: &Caller,
    web: &Web,
    url: String,
    gh: Option<HostPath>,
    max_bytes: u64,
) -> Result<ForgeFetchResponse, RpcError> {
    let params = ForgeFetchParams::new(url, "forge.test", gh, max_bytes);
    fetch(machine, caller.clone(), params, web).await
}

// Covers: a fetch goes only to the forge's host, the hosts under it and
// GitHub's image hosts, over https, with no user, password or port, as
// reqwest reads the URL: no lookalike, userinfo, backslash or port reaches
// another host, such as one in the machine's private network.
// Owner: daemon host calls.
#[test]
fn only_the_forges_hosts_are_fetched() {
    let cases = [
        ("https://github.com/user-attachments/assets/1", true),
        ("https://GitHub.com/a.png", true),
        ("https://github.com:443/a.png", true),
        ("https://api.github.com/x", true),
        (
            "https://private-user-images.githubusercontent.com/1.png",
            true,
        ),
        (
            "https://github-production-user-asset-6210df.s3.amazonaws.com/1.png",
            true,
        ),
        ("http://github.com/a.png", false),
        ("https://githubusercontent.com/a.png", false),
        ("https://example.com/a.png", false),
        ("https://169.254.169.254/latest/meta-data", false),
        ("https://localhost/a.png", false),
        ("https://github.com.evil.example/a.png", false),
        ("https://x.githubusercontent.com@10.0.0.1/a.png", false),
        ("https://github.com:x@github.com/a.png", false),
        ("https://10.0.0.1\\.githubusercontent.com/a.png", false),
        (
            "https://user-images.githubusercontent.com:8080/a.png",
            false,
        ),
        ("file:///etc/passwd", false),
        ("https:///a.png", false),
    ];
    for (url, fetched) in cases {
        let parsed = Url::parse(url).unwrap();
        let answer = allowed(&parsed, "github.com", &Web::public());
        assert_eq!(answer.is_ok(), fetched, "{url}");
        if let Err(error) = answer {
            assert_eq!(error.code, ErrorCode::ForgeFetchRefused.code(), "{url}");
        }
    }
}

// Covers: the token goes to the forge's host exactly, its case aside, over
// https: never over http, to a host under it, one that only starts like
// it, one behind a user, or one on another port.
// Owner: daemon host calls.
#[test]
fn the_token_goes_to_the_forge_alone() {
    let cases = [
        ("https://github.com/user-attachments/assets/1", true),
        ("https://GitHub.com/a.png", true),
        ("https://github.com?x", true),
        ("http://github.com/a.png", false),
        ("https://api.github.com/a.png", false),
        ("https://avatars.githubusercontent.com/u/1", false),
        ("https://github.com.evil.example/a.png", false),
        ("https://github.com@evil.example/a.png", false),
        ("https://github.com:8443/a.png", false),
    ];
    for (url, sends) in cases {
        let parsed = Url::parse(url).unwrap();
        assert_eq!(
            signs_in(&parsed, "GitHub.com", &Web::public()),
            sends,
            "{url}"
        );
    }
}

// Covers: a Discord picture can neither take a token nor redirect, even on the CDN.
// Owner: daemon host calls.
#[cfg(unix)]
#[tokio::test]
async fn discord_avatars_are_unsigned_and_never_redirect() {
    let server = serve(|asked, _| match asked.target.as_str() {
        "/picture" => picture(b"PNG"),
        _ => moved("/picture"),
    })
    .await;
    let (machine, caller) = (machine_in(&[]), caller());
    let web = web(server.port, TEST_BUDGET);
    let params = |host, at, path| {
        ForgeFetchParams::new(
            format!("http://{at}:{}{path}", server.port),
            host,
            /*gh*/ None,
            /*max_bytes*/ 1024,
        )
    };
    let picture = params("discord-avatar", DISCORD_CDN, "/picture");
    let fetched = fetch(&machine, caller.clone(), picture, &web)
        .await
        .unwrap();
    assert_eq!(
        read_out(&caller, fetched.stream).await,
        (b"PNG".to_vec(), HostStreamEnd::Done)
    );
    let dir = tempfile::tempdir().unwrap();
    let gh = dir.path().join("gh");
    write_program(&gh, "#!/bin/sh\necho secret\n");
    let mut direct = params(DISCORD_CDN, DISCORD_CDN, "/moved");
    direct.gh = Some(host(&gh));
    for request in [
        params("discord-avatar", "x.githubusercontent.com", "/picture"),
        params("discord-avatar", DISCORD_CDN, "/moved"),
        direct,
    ] {
        let error = fetch(&machine, caller.clone(), request, &web)
            .await
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::ForgeFetchRefused.code());
    }
    assert_eq!(
        server.asked(),
        [
            Asked::new(DISCORD_CDN, "/picture", /*authorization*/ None),
            Asked::new(DISCORD_CDN, "/moved", /*authorization*/ None),
            Asked::new(DISCORD_CDN, "/moved", /*authorization*/ None),
        ]
    );
}

// Covers: a fetch follows up to FORGE_FETCH_MAX_REDIRECTS redirects, full
// or relative, each checked as the URL was, signing only the requests to
// the forge's host with the token gh gives: never a host under it or one a
// redirect names. One more redirect, or one to a host not allowed, is
// refused, and that host is never asked.
// Owner: daemon host calls.
#[cfg(unix)]
#[tokio::test]
async fn a_fetch_follows_checked_redirects_and_signs_the_forge_alone() {
    let server = serve(|asked, port| match asked.target.as_str() {
        "/moved" => moved(&format!("http://img.forge.test:{port}/under")),
        "/under" => moved(&format!("http://x.githubusercontent.com:{port}/storage")),
        "/storage" => moved("/picture"),
        "/picture" => picture(b"PNG"),
        "/away" => moved(&format!("http://elsewhere.test:{port}/picture")),
        "/loop" => moved("/loop"),
        _ => not_found(),
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let gh = dir.path().join("gh");
    write_program(
        &gh,
        "#!/bin/sh\n[ \"$*\" = 'auth token --hostname=forge.test' ] && echo secret\n",
    );
    let (machine, caller) = (machine_in(&[]), caller());
    let web = web(server.port, FORGE_DEADLINE);
    let at = |path: &str| format!("http://forge.test:{}{path}", server.port);
    let fetch = |path: &str| fetch_on(&machine, &caller, &web, at(path), Some(host(&gh)), 1 << 20);

    let fetched = fetch("/moved").await.unwrap();
    assert_eq!(
        read_out(&caller, fetched.stream).await,
        (b"PNG".to_vec(), HostStreamEnd::Done)
    );
    let signed = Some("Bearer secret");
    assert_eq!(
        server.asked(),
        [
            Asked::new("forge.test", "/moved", signed),
            Asked::new("img.forge.test", "/under", None),
            Asked::new("x.githubusercontent.com", "/storage", None),
            Asked::new("x.githubusercontent.com", "/picture", None),
        ]
    );

    let looped = fetch("/loop").await.unwrap_err();
    let away = fetch("/away").await.unwrap_err();
    for refused in [&looped, &away] {
        assert_eq!(
            refused.code,
            ErrorCode::ForgeFetchRefused.code(),
            "{refused:?}"
        );
    }
    let mut asked = server.asked();
    let after = asked.split_off(4);
    let looping = Asked::new("forge.test", "/loop", signed);
    let expected = [
        vec![looping; 1 + FORGE_FETCH_MAX_REDIRECTS as usize],
        vec![Asked::new("forge.test", "/away", signed)],
    ]
    .concat();
    assert_eq!(after, expected);
}

// Covers: a picture that says it is longer than max_bytes is refused
// before any stream opens, naming its length and the limit; one that
// doesn't say so streams max_bytes and ends truncated; one exactly
// max_bytes long is whole; an error status fails, retryably, saying it.
// Owner: daemon host calls.
#[tokio::test]
async fn a_picture_past_the_limit_is_refused_or_cut() {
    let server = serve(|asked, _| match asked.target.as_str() {
        "/said" => picture(&[b'x'; 2000]),
        "/unsaid" => unsized_picture(&[b'x'; 2000]),
        "/exact" => picture(&[b'x'; 1000]),
        _ => not_found(),
    })
    .await;
    let (machine, caller) = (machine_in(&[]), caller());
    let web = web(server.port, FORGE_DEADLINE);
    let at = |path: &str| format!("http://forge.test:{}{path}", server.port);
    let fetch = |path: &str| fetch_on(&machine, &caller, &web, at(path), None, 1000);

    let said = fetch("/said").await.unwrap_err();
    assert_eq!(said.code, ErrorCode::ForgeFetchRefused.code());
    assert!(
        said.message.contains("2000") && said.message.contains("1000"),
        "{}",
        said.message
    );
    let unsaid = fetch("/unsaid").await.unwrap();
    assert_eq!(
        read_out(&caller, unsaid.stream).await,
        (vec![b'x'; 1000], HostStreamEnd::Truncated)
    );
    let exact = fetch("/exact").await.unwrap();
    assert_eq!(
        read_out(&caller, exact.stream).await,
        (vec![b'x'; 1000], HostStreamEnd::Done)
    );
    let gone = fetch("/gone").await.unwrap_err();
    assert_eq!(
        (gone.code, gone.message.as_str()),
        (
            ErrorCode::HostCallFailed.code(),
            "It answered 404 Not Found."
        )
    );
}

// Covers: a fetch has its deadline in all: a forge that never answers
// fails the call, and one that stops partway through the picture fails
// its stream, rather than holding either open.
// Owner: daemon host calls.
#[tokio::test]
async fn a_fetch_that_hangs_fails_at_its_deadline() {
    let server = serve(|asked, _| match asked.target.as_str() {
        "/picture" => picture(b"PNG"),
        "/partway" => b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\npartial".to_vec(),
        _ => Vec::new(),
    })
    .await;
    let (machine, caller) = (machine_in(&[]), caller());
    // A deadline no answer here comes near; the test moves the clock past
    // it once the fetch is where it should fail.
    let web = web(server.port, Duration::from_secs(60));
    let at = |path: &str| format!("http://forge.test:{}{path}", server.port);
    let late = "It didn't come within";

    let warm = fetch_on(&machine, &caller, &web, at("/picture"), None, 1000)
        .await
        .unwrap();
    assert_eq!(read_out(&caller, warm.stream).await.1, HostStreamEnd::Done);
    let partway = fetch_on(&machine, &caller, &web, at("/partway"), None, 1000)
        .await
        .unwrap();
    // The body's first bytes come on the real clock; only then is the
    // clock moved past the deadline, as the rest never comes.
    let mut bytes = Vec::new();
    tokio::time::timeout(TEST_BUDGET, async {
        while bytes.len() < b"partial".len() {
            let (chunk, end) = read_chunk(&caller, &partway.stream, bytes.len()).await;
            assert_eq!(end, None, "the stream ended before its deadline");
            bytes.extend(chunk);
        }
    })
    .await
    .expect("the body's first bytes come within TEST_BUDGET (10 s)");
    tokio::time::pause();
    tokio::time::advance(web.deadline).await;
    let (rest, end) = read_out_from(&caller, &partway.stream, bytes.len()).await;
    assert_eq!((bytes, rest), (b"partial".to_vec(), Vec::new()));
    assert!(
        matches!(&end, HostStreamEnd::Failed { message, .. } if message.starts_with(late)),
        "{end:?}"
    );

    // The silent fetch starts on the real clock, and the clock moves past
    // its deadline only once the server has its request.
    tokio::time::resume();
    let silent = fetch_on(&machine, &caller, &web, at("/silent"), None, 1000);
    tokio::pin!(silent);
    tokio::time::timeout(TEST_BUDGET, async {
        while !server.asked().iter().any(|asked| asked.target == "/silent") {
            tokio::select! {
                biased;
                ended = &mut silent => panic!("the fetch ended before the server had it: {ended:?}"),
                () = tokio::task::yield_now() => {}
            }
        }
    })
    .await
    .expect("the server gets the request within TEST_BUDGET (10 s)");
    tokio::time::pause();
    tokio::time::advance(web.deadline).await;
    let silent = silent.await.unwrap_err();
    assert_eq!(silent.code, ErrorCode::HostCallFailed.code());
    assert!(silent.message.starts_with(late), "{}", silent.message);
}

// Covers: a fetch goes through the proxy the login's environment names,
// as curl did for rho-ui, so a machine that reaches the web through one
// still loads pictures.
// Owner: daemon host calls.
#[tokio::test]
async fn a_fetch_goes_through_the_logins_proxy() {
    let proxy = serve(|_, _| picture(b"PNG")).await;
    let address = format!("http://127.0.0.1:{}", proxy.port);
    let (machine, caller) = (machine_in(&[("https_proxy", address.as_str())]), caller());
    // No host is found on this machine: only the proxy reaches it.
    let web = Web {
        resolve: Vec::new(),
        ..web(9, FORGE_DEADLINE)
    };
    let url = "http://forge.test:9/picture";

    let fetched = fetch_on(&machine, &caller, &web, url.to_owned(), None, 1000)
        .await
        .unwrap();
    assert_eq!(
        read_out(&caller, fetched.stream).await,
        (b"PNG".to_vec(), HostStreamEnd::Done)
    );
    assert_eq!(proxy.asked(), [Asked::new("forge.test", url, None)]);
}

// Covers: a SOCKS proxy in the login's environment, which the daemon's
// fetch can't go through, fails the fetch naming the variable, rather
// than being passed by or used as an http one, and the message never
// carries the proxy's password.
// Owner: daemon host calls.
#[tokio::test]
async fn a_socks_proxy_is_refused_by_name() {
    let (machine, caller) = (
        machine_in(&[("all_proxy", "SOCKS5H://rho:hunter2@127.0.0.1:1080")]),
        caller(),
    );
    let web = web(9, FORGE_DEADLINE);
    let url = "http://forge.test:9/picture".to_owned();

    let refused = fetch_on(&machine, &caller, &web, url, None, 1000)
        .await
        .unwrap_err();
    assert_eq!(refused.code, ErrorCode::HostCallFailed.code());
    assert_eq!(
        refused.message,
        "The login's all_proxy names a socks5h proxy, which the daemon can't fetch through: only an http or https one."
    );
}

// Covers: a hop to the forge's host that fails after gh gave no token says
// why it went unsigned, in gh's words, as a private repository's picture
// answers 404 to an unsigned fetch; a hop to another host, never signed,
// says nothing of it.
// Owner: daemon host calls.
#[cfg(unix)]
#[tokio::test]
async fn a_failed_fetch_says_why_it_went_unsigned() {
    let server = serve(|_, _| not_found()).await;
    let dir = tempfile::tempdir().unwrap();
    let gh = dir.path().join("gh");
    write_program(
        &gh,
        "#!/bin/sh\necho 'no oauth token found for forge.test' >&2\nexit 1\n",
    );
    let (machine, caller) = (machine_in(&[]), caller());
    let web = web(server.port, FORGE_DEADLINE);
    let fetch = |to: &str| {
        let url = format!("http://{to}:{}/picture", server.port);
        fetch_on(&machine, &caller, &web, url, Some(host(&gh)), 1000)
    };

    let forge = fetch("forge.test").await.unwrap_err();
    assert_eq!(
        forge.message,
        "It answered 404 Not Found; it went unsigned: gh auth token failed: no oauth token found for forge.test."
    );
    let image_host = fetch("x.githubusercontent.com").await.unwrap_err();
    assert_eq!(image_host.message, "It answered 404 Not Found.");
}
