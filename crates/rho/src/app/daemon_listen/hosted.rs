//! What the addresses serve: one bridge and one MCP server between them,
//! by the code of `rho daemon serve --http` and `rho mcp serve --http`.

use std::{
    convert::Infallible,
    future::Future,
    net::SocketAddr,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
};

use anyhow::Context as _;
use bytes::Bytes;
use http_body_util::{BodyExt as _, Empty};
use hyper::{
    body::{Body as _, Frame, Incoming, SizeHint},
    Request, Response, StatusCode,
};
use rho_protocol::ClientEnvironment;
use rho_sdk::CancellationToken;
use tokio::net::TcpListener;

use super::{
    record::{ListenAddress, Serves},
    state::Served,
};
use crate::{
    app::{
        daemon_http::hosted::{AddressEnd, HostedAddress, HostedBridge},
        http_connection::{self, Body, HalfSent},
        http_guard::{is_private, AllowedHost, AllowedOrigin},
        http_newcomers::{Newcomers, Progress},
        mcp_server::{HttpMcp, HttpMcpAddress, ENDPOINT},
        running_records::Registration,
        server_log::ServerLog,
    },
    caller_context::outside_sessions,
    client_variables::same_name,
    workspace::ProjectTrusts,
};

/// What runs behind the addresses.
pub(super) struct Hosted {
    /// Unless no address serves it.
    pub(super) bridge: Option<HostedBridge>,
    /// Unless no address serves it.
    pub(super) mcp: Option<Arc<HttpMcp>>,
    /// One for all, so more addresses hold no more connections open.
    newcomers: Newcomers,
}

impl Hosted {
    pub(super) fn new(bridge: Option<HostedBridge>, mcp: Option<Arc<HttpMcp>>) -> Self {
        Self {
            bridge,
            mcp,
            newcomers: Newcomers::new(ServerLog::Daemon),
        }
    }

    /// What `entry` asks for, unless it is on an address this machine may
    /// not serve plain HTTP on.
    pub(super) fn on(&self, entry: &ListenAddress) -> anyhow::Result<HostedOn> {
        let ip = entry.address.ip();
        anyhow::ensure!(is_private(ip), "not a loopback or private network address");
        // The status shows any client why, so not which, which the log says:
        // hosts and origins are the machine's own business.
        let invalid = |error: anyhow::Error| {
            tracing::warn!(address = %entry.address, "not listening for other machines: {error:#}");
            anyhow::anyhow!("one of its allowed hosts or origins is not valid")
        };
        let (hosts, origins) = (&entry.allowed_hosts, &entry.allowed_origins);
        // The MCP server would take one that no request matches.
        for host in hosts {
            AllowedHost::parse(host).map_err(invalid)?;
        }
        let mcp_origins: Vec<_> = origins
            .iter()
            .map(|origin| Ok(AllowedOrigin::parse(origin).map_err(invalid)?.with_port()))
            .collect::<anyhow::Result<_>>()?;
        let environment = entry
            .environment
            .clone()
            .unwrap_or_else(|| for_other_machines(ClientEnvironment::of_this_process()));
        let end = AddressEnd::new();
        let bridge = |environment| {
            let bridge = self.bridge.as_ref().context("the daemon runs no bridge")?;
            bridge
                .on(ip, hosts, origins, environment, end.clone())
                .map_err(invalid)
        };
        let mcp = |environment| {
            let mcp = self.mcp.as_ref().context("the daemon runs no MCP server")?;
            anyhow::Ok(mcp.on(ip, hosts.clone(), mcp_origins.clone(), environment))
        };
        let behind = match entry.serves {
            Serves::Bridge => Behind::Bridge(bridge(environment)?),
            Serves::Mcp => Behind::Mcp(mcp(environment)?),
            Serves::Both => Behind::Both(bridge(environment.clone())?, mcp(environment)?),
        };
        let (bridge, mcp) = (self.bridge.as_ref(), self.mcp.as_ref());
        let refusing = Served {
            devices: bridge
                .filter(|_| entry.serves.bridge())
                .map(|bridge| bridge.tokens().problem()),
            mcp_clients: mcp
                .filter(|_| entry.serves.mcp())
                .map(|mcp| mcp.tokens().problem()),
        };
        Ok(HostedOn {
            behind,
            refusing,
            end,
            newcomers: self.newcomers.clone(),
        })
    }
}

/// `process`, the daemon's own environment or one the record gives, for
/// sessions of an address, without what trusts projects' code and what says which
/// session a process is of: a person or a session's command may have started
/// the daemon by hand, or set the address up, which speaks for nobody on
/// another machine.
pub(super) fn for_other_machines(process: ClientEnvironment) -> ClientEnvironment {
    let trusts = ProjectTrusts::variables();
    outside_sessions(process)
        .into_iter()
        .filter(|(name, _)| !trusts.iter().any(|trust| same_name(name, trust)))
        .collect()
}

/// What answers on one address.
#[derive(Clone)]
enum Behind {
    Bridge(HostedAddress),
    Mcp(HttpMcpAddress),
    Both(HostedAddress, HttpMcpAddress),
}

/// What one address serves.
pub(super) struct HostedOn {
    behind: Behind,
    refusing: Served,
    end: AddressEnd,
    newcomers: Newcomers,
}

impl HostedOn {
    /// Whether it serves the bridge.
    pub(super) fn bridge(&self) -> bool {
        matches!(self.behind, Behind::Bridge(_) | Behind::Both(..))
    }

    /// Whom it refuses, for the daemon's status.
    pub(super) fn refusing(&self) -> Served {
        self.refusing.clone()
    }

    /// What ends the connections it took.
    pub(super) fn end(&self) -> &AddressEnd {
        &self.end
    }

    /// Records that the MCP server listens on `address`, if one does, until
    /// the registration drops.
    pub(super) async fn register(&self, address: SocketAddr) -> Option<Registration> {
        let mcp = match &self.behind {
            Behind::Bridge(_) => return None,
            Behind::Mcp(mcp) | Behind::Both(_, mcp) => mcp.clone(),
        };
        tokio::task::spawn_blocking(move || mcp.register(address))
            .await
            .ok()
            .flatten()
    }

    /// Serves each connection `listener` accepts until `until` resolves, or
    /// the listener fails.
    pub(super) async fn serve(
        &self,
        listener: &TcpListener,
        until: impl Future<Output = ()>,
    ) -> std::io::Result<()> {
        let (behind, cut) = (self.behind.clone(), self.end.cut.clone());
        http_connection::accept_until(
            listener,
            &self.newcomers,
            &self.end.drain,
            HalfSent::Dropped,
            ServerLog::Daemon,
            move |request, peer, progress| {
                let answer = answer(behind.clone(), request, peer, progress);
                until_cut(answer, cut.clone())
            },
            until,
        )
        .await
    }
}

/// Answers `request`, sent by `peer`, by its path: [`ENDPOINT`] is the MCP
/// server's, and any other the bridge's, where the address serves them.
async fn answer(
    behind: Behind,
    request: Request<Incoming>,
    peer: SocketAddr,
    progress: Progress,
) -> Response<Body> {
    match behind {
        Behind::Mcp(mcp) => mcp.handle(request, &progress).await,
        Behind::Both(_, mcp) if request.uri().path() == ENDPOINT => {
            mcp.handle(request, &progress).await
        }
        Behind::Bridge(bridge) | Behind::Both(bridge, _) => {
            bridge.handle(request, peer, &progress).await
        }
    }
}

/// What `answer` comes to, whose body ends early once `cut` is cancelled, as
/// a host's event stream else lasts as long as the host.
async fn until_cut(
    answer: impl Future<Output = Response<Body>>,
    cut: CancellationToken,
) -> Response<Body> {
    let answer = tokio::select! {
        biased;
        answer = answer => answer,
        () = cut.cancelled() => {
            let mut gone = Response::new(Empty::new().boxed());
            *gone.status_mut() = StatusCode::SERVICE_UNAVAILABLE;
            return gone;
        }
    };
    if answer.body().is_end_stream() {
        return answer;
    }
    answer.map(|body| {
        let cut = Box::pin(async move { cut.cancelled().await });
        UntilCut { body, cut }.boxed()
    })
}

/// `body`, until `cut` resolves.
struct UntilCut {
    body: Body,
    cut: Pin<Box<dyn Future<Output = ()> + Send + Sync>>,
}

impl hyper::body::Body for UntilCut {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        if self.cut.as_mut().poll(cx).is_ready() {
            return Poll::Ready(None);
        }
        Pin::new(&mut self.body).poll_frame(cx)
    }

    fn is_end_stream(&self) -> bool {
        self.body.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.body.size_hint()
    }
}

#[cfg(test)]
#[path = "hosted_tests.rs"]
mod tests;
