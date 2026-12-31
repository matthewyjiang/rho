//! What the addresses serve: one bridge and one MCP server between them,
//! by the code of `rho daemon serve --http` and `rho mcp serve --http`.

use std::{future::Future, net::SocketAddr, sync::Arc, time::Duration};

use anyhow::Context as _;
use hyper::{body::Incoming, Request, Response};
use rho_protocol::ClientEnvironment;
use tokio::{net::TcpListener, task::JoinSet};

use super::{
    record::{ListenAddress, Serves},
    state::Served,
};
use crate::app::{
    daemon_http::hosted::{HostedAddress, HostedBridge, RECHECK_INTERVAL},
    http_connection::{self, Body, HalfSent},
    http_guard::{is_private, AllowedHost, AllowedOrigin},
    http_newcomers::{Newcomers, Progress},
    http_upgrade::Drain,
    mcp_server::{HttpMcp, HttpMcpAddress, Registration, ENDPOINT},
    server_log::ServerLog,
};
use rho_other_agents::client_variables::same_name;
use rho_sessions::{caller_context::SESSION_NAMES, workspace::ProjectTrusts};

/// What runs behind the addresses.
pub(super) struct Hosted {
    /// Unless no address serves it.
    pub(super) bridge: Option<HostedBridge>,
    /// Unless no address serves it.
    pub(super) mcp: Option<Arc<HttpMcp>>,
    /// The bridge's too.
    pub(super) drain: Arc<Drain>,
    /// One for all, so more addresses hold no more connections open.
    newcomers: Newcomers,
}

impl Hosted {
    /// What ends as `drain` begins, the bridge included.
    pub(super) fn new(
        bridge: Option<HostedBridge>,
        mcp: Option<Arc<HttpMcp>>,
        drain: Arc<Drain>,
    ) -> Self {
        Self {
            bridge,
            mcp,
            drain,
            newcomers: Newcomers::new(ServerLog::Daemon),
        }
    }

    /// Whom it refuses, for the daemon's status.
    pub(super) fn refusing(&self) -> Served {
        Served {
            devices: self.bridge.as_ref().map(|bridge| bridge.tokens().problem()),
            mcp_clients: self.mcp.as_ref().map(|mcp| mcp.tokens().problem()),
        }
    }

    /// Keeps [`Self::refusing`] true while nobody signs in, until dropped.
    pub(super) fn watch(&self) -> JoinSet<()> {
        let mut watching = JoinSet::new();
        if let Some(bridge) = &self.bridge {
            let tokens = Arc::clone(bridge.tokens());
            watching.spawn(tokens.watch("connections from other machines", RECHECK_INTERVAL));
        }
        if let Some(mcp) = &self.mcp {
            let tokens = Arc::clone(mcp.tokens());
            watching.spawn(tokens.watch("MCP clients", RECHECK_INTERVAL));
        }
        watching
    }

    /// What `entry` asks for, unless it is on an address this machine may
    /// not serve plain HTTP on.
    pub(super) fn on(&self, entry: ListenAddress) -> anyhow::Result<HostedOn> {
        // The status shows any client why, so not which, which the log says:
        // hosts and origins are the machine's own business.
        let mcp_origins = check(&entry).map_err(|error| {
            tracing::warn!(target: "rho_coding_agent::app::daemon_listen::hosted", address = %entry.address, "not to be listened on: {error:#}");
            anyhow::anyhow!("its address, or one of its allowed hosts or origins, is not valid")
        })?;
        let ip = entry.address.ip();
        let (hosts, origins) = (&entry.allowed_hosts, &entry.allowed_origins);
        let environment = entry
            .environment
            .clone()
            .unwrap_or_else(|| for_other_machines(ClientEnvironment::of_this_process()));
        let bridge = |environment| {
            let bridge = self.bridge.as_ref().context("the daemon runs no bridge")?;
            bridge.on(ip, hosts, origins, environment)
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
        Ok(HostedOn {
            behind,
            drain: Arc::clone(&self.drain),
            newcomers: self.newcomers.clone(),
        })
    }

    /// Tells every connection to close after the request it serves, and
    /// waits at most `limit` for them, and for the WebSockets the daemon
    /// closed to end. Returns how many it leaves under way. A host's MCP
    /// event stream is not among them: it lasts as long as the host.
    pub(super) async fn settle(&self, limit: Duration) -> usize {
        self.drain.settle(limit).await
    }

    /// Has the MCP server give up its webhook watches, so that the next
    /// daemon, which may start once this one's lock is gone, resumes them.
    /// Waits at most `limit` for the disk.
    pub(super) async fn give_up_watches(&self, limit: Duration) {
        let Some(mcp) = self.mcp.clone() else {
            return;
        };
        let closed = tokio::task::spawn_blocking(move || mcp.close());
        match tokio::time::timeout(limit, closed).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                tracing::error!(target: "rho_coding_agent::app::daemon_listen::hosted", %error, "giving up the webhook watches broke off")
            }
            Err(_elapsed) => {
                tracing::warn!(target: "rho_coding_agent::app::daemon_listen::hosted", "still writing the webhook watches after CLOSE_TIMEOUT ({limit:?}); the next daemon may start without them")
            }
        }
    }
}

/// Whether `entry` may be served, with the origins its MCP server takes.
pub fn check(entry: &ListenAddress) -> anyhow::Result<Vec<String>> {
    let private = is_private(entry.address.ip());
    anyhow::ensure!(private, "not a loopback or private network address");
    // The MCP server would take one that no request matches.
    for host in &entry.allowed_hosts {
        AllowedHost::parse(host)?;
    }
    let origins = entry.allowed_origins.iter();
    origins
        .map(|origin| Ok(AllowedOrigin::parse(origin)?.with_port()))
        .collect()
}

/// The daemon's own environment `process`, for sessions of an address the
/// record gives none, without what trusts projects' code and what says which
/// session a process is of: a person or a session's command may have started
/// the daemon by hand, which speaks for nobody on another machine.
fn for_other_machines(process: ClientEnvironment) -> ClientEnvironment {
    let trusts = ProjectTrusts::variables();
    rho_host_process::child_env::without_names(process, SESSION_NAMES)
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
    drain: Arc<Drain>,
    newcomers: Newcomers,
}

impl HostedOn {
    /// Whether it serves the bridge.
    pub(super) fn bridge(&self) -> bool {
        matches!(self.behind, Behind::Bridge(_) | Behind::Both(..))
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
        let behind = self.behind.clone();
        http_connection::accept_until(
            listener,
            &self.newcomers,
            &self.drain,
            HalfSent::Dropped,
            ServerLog::Daemon,
            move |request, peer, progress| answer(behind.clone(), request, peer, progress),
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

#[cfg(test)]
#[path = "hosted_tests.rs"]
mod tests;
