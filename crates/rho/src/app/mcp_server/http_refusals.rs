//! The requests `rho mcp serve --http` refuses, said on stderr, which a
//! service's journal keeps. Without them, a host stuck on an MCP session
//! the server no longer knows fails every call, and nothing on the server
//! says why.
//!
//! A refusal is a 4xx answer on the endpoint that is not a JSON-RPC error:
//! the server's own (a missing or unknown bearer token, a session the token
//! does not own) and rmcp's (no session ID, a `Host` or `Origin` it does
//! not allow). A JSON-RPC error is an answer the host reads, so it is not
//! said here, nor is mcp-remote's probe ([`Asked::probe`]). A line names
//! the method, the endpoint, the status and its reason, and, once the
//! request's token is known, the token's name and the client that used it
//! last (`token-uses.json`). It never names the token's secret, the
//! `Mcp-Session-Id`, or a body: a reason is read only from refusals whose
//! texts quote no body, and the request's session ID and secret are cut
//! from it. Counts of a window still open when the server stops or upgrades
//! are not said.
//!
//! A stuck host refuses the same way with every call, so the first refusal
//! of each token and status is said at once, and the ones like it within
//! [`WINDOW`] are only counted, then said in one line as it ends.

use std::{
    collections::HashMap,
    io::Write as _,
    path::PathBuf,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use http_body_util::{BodyExt, Full};
use hyper::{body::Body as _, header, Method, Request, Response, StatusCode};
use rmcp::transport::common::http_header::{HEADER_MCP_PROTOCOL_VERSION, HEADER_SESSION_ID};

use super::{sessions::Owner, Body, ENDPOINT};
use crate::app::{
    http_guard::bearer_token,
    mcp_server::status::{self, UsedBy},
};

/// How long refusals like one just said are only counted.
//
// A stuck host sends nothing between its calls (mcp-remote 0.18.1 bridged
// to this server, after a restart: no request in 20 s idle), so it is
// refused as often as its host calls a tool, and a loop sends 50 refused
// requests in 0.18 s over loopback (one Linux workstation, debug build).
// The window holds each token and status to one line a minute, however
// fast, while the first still comes at once. A minute is the summary's
// wording and how last use is shown (`status::uses::WRITE_INTERVAL`);
// journald's default limit, 10,000 lines in 30 s per service, is far off.
const WINDOW: Duration = Duration::from_secs(60);

/// The longest refusal text read as the reason.
//
// The longest fixed text rmcp 3.11 refuses with is its 406's "Not
// Acceptable: Client must accept both application/json and
// text/event-stream", 79 bytes; this server's own are shorter.
const MAX_REASON_BYTES: u64 = 128;

/// The fewest characters a value must have to be cut from a reason.
//
// rmcp's session IDs are 36-character UUIDs, and this server's secrets are
// `rho_mcp_` and 64 hex digits (`http_guard::new_secret`). A shorter value
// sent in their place is neither, and cutting it would only garble the
// words of a line, as a bearer `token` would `invalid bearer token`.
const MIN_SECRET_CHARS: usize = 16;

/// What a line may say of a request, taken before it is served.
pub(super) struct Asked {
    method: Method,
    /// A GET without a session ID or a protocol version. mcp-remote sends
    /// one before it initializes, to learn whether the server wants OAuth,
    /// and rmcp answers it 400; that 400 is not said. A host of protocol
    /// 2025-03-26, which sends no version, reopening its stream without a
    /// session looks the same, but its calls, which are POSTs, are said.
    probe: bool,
    /// What the request carried that no line may show: its session ID and
    /// bearer secret, cut from any reason that would quote them.
    secrets: Vec<String>,
}

impl Asked {
    pub(super) fn of<B>(request: &Request<B>) -> Self {
        let headers = request.headers();
        let session = headers
            .get(HEADER_SESSION_ID)
            .and_then(|id| id.to_str().ok())
            .map(str::to_owned);
        let probe = request.method() == Method::GET
            && session.is_none()
            && !headers.contains_key(HEADER_MCP_PROTOCOL_VERSION);
        Self {
            method: request.method().clone(),
            probe,
            secrets: session
                .into_iter()
                .chain(bearer_token(request))
                .filter(|secret| secret.chars().count() >= MIN_SECRET_CHARS)
                .collect(),
        }
    }

    /// `reason` with each of the request's secrets cut out.
    fn redact(&self, reason: String) -> String {
        self.secrets.iter().fold(reason, |reason, secret| {
            reason.replace(secret.as_str(), "<redacted>")
        })
    }
}

/// One request the server refused, as a line says it.
struct Refused {
    kind: Kind,
    method: Method,
    reason: String,
}

impl Refused {
    /// The line said for this refusal, naming `client` as the token's last.
    fn line(&self, client: Option<&UsedBy>) -> String {
        let mut line = format!(
            "rho mcp serve: refused {} {ENDPOINT}: {} {}",
            self.method,
            self.kind.status.as_u16(),
            self.reason
        );
        if let Some(Owner(token)) = &self.kind.token {
            line.push_str(&format!(" (token {token}"));
            if let Some(client) = client {
                line.push_str(&format!(
                    ", last used by {} {}",
                    client.name, client.version
                ));
            }
            line.push(')');
        }
        line
    }
}

/// What refusals are counted together: those of one token, or of none, with
/// one status.
#[derive(Clone, PartialEq, Eq, Hash)]
struct Kind {
    token: Option<Owner>,
    status: StatusCode,
    /// Without a token, the reason too, so a scanner sending none cannot
    /// hide a host that still sends a secret from before a rotation. Only
    /// this server's two fixed 401 texts come without a token: rmcp sees a
    /// request only once its token is known.
    tokenless: Option<String>,
}

impl Kind {
    /// The line said as a window that counted `counted` refusals ends.
    fn summary(&self, counted: u64) -> String {
        let requests = if counted == 1 { "request" } else { "requests" };
        let status = match &self.tokenless {
            Some(reason) => format!("{} {reason}", self.status.as_u16()),
            None => self.status.as_u16().to_string(),
        };
        let mut line = format!(
            "rho mcp serve: refused {counted} more {requests} with {status} in the last {} s",
            WINDOW.as_secs()
        );
        if let Some(Owner(token)) = &self.token {
            line.push_str(&format!(" (token {token})"));
        }
        line
    }
}

/// Whether a refusal is said or only counted.
#[derive(Debug, PartialEq, Eq)]
enum Admit {
    /// Said now: it opens a window for its kind.
    Say,
    /// Counted in its kind's open window.
    Count,
}

/// The open windows, each with how many refusals it counted.
#[derive(Default)]
struct Windows(HashMap<Kind, u64>);

impl Windows {
    /// Whether a refusal of `kind` is said, opening a window, or counted.
    fn admit(&mut self, kind: &Kind) -> Admit {
        match self.0.get_mut(kind) {
            Some(counted) => {
                *counted += 1;
                Admit::Count
            }
            None => {
                self.0.insert(kind.clone(), 0);
                Admit::Say
            }
        }
    }

    /// Ends `kind`'s window and returns how many refusals it counted. One
    /// that counted any opens the next at once, so a host that keeps on is
    /// said once a window; the next refusal after one that counted none is
    /// said again.
    fn close(&mut self, kind: &Kind) -> u64 {
        match self.0.get_mut(kind) {
            Some(0) | None => {
                self.0.remove(kind);
                0
            }
            Some(counted) => std::mem::take(counted),
        }
    }
}

/// Where lines go: stderr, but for tests.
type Sink = Arc<dyn Fn(&str) + Send + Sync>;

/// Says the server's refusals on stderr: the first of each kind at once,
/// then how many more each [`WINDOW`].
pub(super) struct Refusals {
    /// `<rho home>/mcp-serve`, which keeps `token-uses.json`.
    dir: PathBuf,
    windows: Arc<Mutex<Windows>>,
    say: Sink,
}

impl Refusals {
    pub(super) fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            windows: Arc::default(),
            say: Arc::new(say_on_stderr),
        }
    }

    /// Hands back `response`, the answer to request `asked`, which carried
    /// `token`, after saying it when it refuses the request.
    pub(super) async fn observe(
        &self,
        asked: Asked,
        token: Option<Owner>,
        response: Response<Body>,
    ) -> Response<Body> {
        if asked.probe && response.status() == StatusCode::BAD_REQUEST {
            return response;
        }
        let (response, reason) = refusal_reason(response).await;
        let Some(reason) = reason else {
            return response;
        };
        let reason = asked.redact(reason);
        let kind = Kind {
            tokenless: token.is_none().then(|| reason.clone()),
            token,
            status: response.status(),
        };
        self.note(Refused {
            kind,
            method: asked.method,
            reason,
        })
        .await;
        response
    }

    /// Says `refused`, unless a refusal of its kind was said within the
    /// window, which counts it instead. The line is said before this
    /// returns, so it comes before the host has its answer, and by a task
    /// of its own, so a host that hangs up meanwhile cannot leave the
    /// window open without the timer that closes it.
    async fn note(&self, refused: Refused) {
        if lock(&self.windows).admit(&refused.kind) == Admit::Count {
            return;
        }
        let (dir, windows, say) = (
            self.dir.clone(),
            Arc::clone(&self.windows),
            Arc::clone(&self.say),
        );
        let (said, heard) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let client = match &refused.kind.token {
                Some(Owner(token)) => {
                    let token = token.clone();
                    tokio::task::spawn_blocking(move || status::last_client(&dir, &token))
                        .await
                        .ok()
                        .flatten()
                }
                None => None,
            };
            say(&refused.line(client.as_ref()));
            let _ = said.send(());
            loop {
                tokio::time::sleep(WINDOW).await;
                let counted = lock(&windows).close(&refused.kind);
                if counted == 0 {
                    break;
                }
                say(&refused.kind.summary(counted));
            }
        });
        let _ = heard.await;
    }
}

/// Writes `line` to stderr. Unlike `eprintln!`, it does not panic once
/// stderr is closed, which would cut short the connection the request came
/// on.
fn say_on_stderr(line: &str) {
    let _ = writeln!(std::io::stderr().lock(), "{line}");
}

fn lock(windows: &Mutex<Windows>) -> std::sync::MutexGuard<'_, Windows> {
    windows.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether `response` refuses its request, and if so, why: for a status
/// whose texts name nothing of the request's body, its body when that is a
/// short plain text, as this server's and rmcp's refusals are, else the
/// status's own reason. rmcp's 415 text, for one, quotes the body's parse
/// error. Hands the response back whole.
async fn refusal_reason(response: Response<Body>) -> (Response<Body>, Option<String>) {
    let status = response.status();
    let json = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("application/json"));
    if !status.is_client_error() || json {
        return (response, None);
    }
    let canonical = || status.canonical_reason().unwrap_or("refused").to_owned();
    let readable = matches!(
        status,
        StatusCode::BAD_REQUEST
            | StatusCode::UNAUTHORIZED
            | StatusCode::FORBIDDEN
            | StatusCode::NOT_FOUND
            | StatusCode::METHOD_NOT_ALLOWED
            | StatusCode::NOT_ACCEPTABLE
    );
    let short = response
        .body()
        .size_hint()
        .exact()
        .is_some_and(|size| size <= MAX_REASON_BYTES);
    if !readable || !short {
        return (response, Some(canonical()));
    }
    let (parts, body) = response.into_parts();
    let Ok(collected) = body.collect().await;
    let bytes = collected.to_bytes();
    let reason: String = String::from_utf8_lossy(&bytes)
        .chars()
        .filter(|character| !character.is_control())
        .collect();
    let reason = if reason.is_empty() {
        canonical()
    } else {
        reason
    };
    let response = Response::from_parts(parts, Full::new(bytes).boxed());
    (response, Some(reason))
}

#[cfg(test)]
#[path = "http_refusals_tests.rs"]
mod tests;
