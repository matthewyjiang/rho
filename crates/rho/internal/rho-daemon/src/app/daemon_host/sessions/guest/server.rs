//! Guest-only HTTP/1. Each grant owns every connection, including slow readers.
use super::{Grant, GuestAccess, Pack, MAX_TEXT};
use bytes::Bytes;
use http::{header, Method, Request, Response, StatusCode};
use http_body_util::{BodyExt, Full, Limited};
use hyper::{body::Incoming, server::conn::http1, service::service_fn};
use hyper_util::rt::TokioIo;
use serde::Deserialize;
use std::{convert::Infallible, sync::Arc, time::Duration};
use subtle::ConstantTimeEq;
use tokio::{
    net::TcpListener,
    sync::Mutex,
    task::JoinSet,
    time::{interval, timeout},
};

use rho_other_agents::accept::Accepting;

type Reply = Response<Full<Bytes>>;
struct Server {
    pack: Pack,
    grant: Arc<Grant>,
    token: String,
    feed: Mutex<()>,
}

pub(super) async fn serve(listener: TcpListener, pack: Pack, grant: Arc<Grant>, token: String) {
    let server = Arc::new(Server {
        pack,
        grant: Arc::clone(&grant),
        token,
        feed: Mutex::new(()),
    });
    let mut listening = &listener;
    let mut accepting = Accepting::new(
        |notice| tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::guest::server", "guest link: {notice}"),
    );
    let mut connections = JoinSet::new();
    let mut poll = interval(Duration::from_secs(1));
    poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    // One cold page requests 11 assets, followed by one poll at a time.
    const CONNECTIONS: usize = 2 * (super::pack::FILES.len() + 1);
    loop {
        tokio::select! {
            biased;
            () = grant.end.cancelled() => break,
            _ = poll.tick() => {
                tokio::select! {
                    () = grant.end.cancelled() => break,
                    valid = grant.authorized() => if !valid { break },
                }
            }
            Some(_) = connections.join_next() => {}
            incoming = accepting.next(&mut listening), if connections.len() < CONNECTIONS => {
                let (socket, _) = match incoming {
                    Ok(accepted) => accepted,
                    Err(error) => {
                        tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::guest::server", %error, "the guest link stopped taking connections");
                        break;
                    }
                };
                connections.spawn(Arc::clone(&server).connection(socket));
            }
        }
    }
    grant.end.cancel();
    drop(listener);
    connections.shutdown().await;
}

fn empty(status: StatusCode) -> Reply {
    let mut response = Response::new(Full::default());
    *response.status_mut() = status;
    response
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Feed {
    #[serde(default)]
    token: String,
    prompt: Option<String>,
}

pub(super) enum Denied {
    Unknown,
    Busy,
    Closed,
}
impl Server {
    async fn connection(self: Arc<Self>, socket: tokio::net::TcpStream) {
        let service = service_fn(|request| async {
            let mut reply = self.request(request).await.unwrap_or_else(empty);
            reply.headers_mut().insert(
                header::CACHE_CONTROL,
                header::HeaderValue::from_static("no-store"),
            );
            Ok::<_, Infallible>(reply)
        });
        let connection = http1::Builder::new()
            .keep_alive(false)
            .serve_connection(TokioIo::new(socket), service);
        let _ = timeout(Duration::from_secs(30), connection).await;
    }

    async fn request(&self, request: Request<Incoming>) -> Result<Reply, StatusCode> {
        if !self.grant.open() {
            return Err(StatusCode::FORBIDDEN);
        }
        if request.uri().path() != "/guest/feed" {
            if !matches!(*request.method(), Method::GET | Method::HEAD) {
                return Err(StatusCode::METHOD_NOT_ALLOWED);
            }
            let (mime, bytes) = self
                .pack
                .get(request.uri().path())
                .ok_or(StatusCode::NOT_FOUND)?;
            return Response::builder()
                .header(header::CONTENT_TYPE, mime)
                .header(header::CONTENT_ENCODING, "gzip")
                .body(Full::new(bytes))
                .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR);
        }
        if request.method() != Method::POST {
            return Err(StatusCode::METHOD_NOT_ALLOWED);
        }
        if !request
            .headers()
            .get_all(header::ORIGIN)
            .iter()
            .eq([self.grant.info.origin.as_str()])
        {
            return Err(StatusCode::FORBIDDEN);
        }
        if !request
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.split(';').next())
            .is_some_and(|s| s.trim().eq_ignore_ascii_case("application/json"))
        {
            return Err(StatusCode::UNSUPPORTED_MEDIA_TYPE);
        }
        // JSON can escape every byte as six bytes, plus the token and field names.
        let body = Limited::new(request.into_body(), 6 * MAX_TEXT + 128)
            .collect()
            .await
            .map_err(|_| StatusCode::PAYLOAD_TOO_LARGE)?
            .to_bytes();
        let Feed { token, prompt } = serde_json::from_slice(&body).map_err(|e| {
            if e.is_data() {
                StatusCode::UNPROCESSABLE_ENTITY
            } else {
                StatusCode::BAD_REQUEST
            }
        })?;
        if !bool::from(self.token.as_bytes().ct_eq(token.as_bytes())) {
            return Err(StatusCode::FORBIDDEN);
        }
        let _guard = self.feed.try_lock().map_err(|_| StatusCode::CONFLICT)?;
        if !self.grant.authorized().await {
            return Err(StatusCode::FORBIDDEN);
        }
        let writable = self.grant.info.access == GuestAccess::Prompt;
        if let Some(text) = prompt {
            if !writable {
                return Err(StatusCode::FORBIDDEN);
            }
            if text.len() > MAX_TEXT {
                return Err(StatusCode::PAYLOAD_TOO_LARGE);
            }
            self.grant.prompt(&text).await.map_err(|e| match e {
                Denied::Unknown => StatusCode::BAD_GATEWAY,
                Denied::Busy => StatusCode::CONFLICT,
                Denied::Closed => StatusCode::FORBIDDEN,
            })?;
        }
        let session = self.grant.session.upgrade().ok_or(StatusCode::FORBIDDEN)?;
        let snapshot = session.feed.guest_snapshot(writable);
        let body = serde_json::to_vec(&snapshot).map_err(|_| StatusCode::BAD_GATEWAY)?;
        if !self.grant.open() {
            return Err(StatusCode::FORBIDDEN);
        }
        Response::builder()
            .header(header::CONTENT_TYPE, "application/json")
            .body(Full::new(Bytes::from(body)))
            .map_err(|_| StatusCode::BAD_GATEWAY)
    }
}
