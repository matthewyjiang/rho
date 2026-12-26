//! Which servers of their own still accept connections, for `rho daemon
//! service off`: a person who shuts others out must hear of each that rho
//! left alone.
//!
//! What each server records as it listens says so, whichever way it was
//! started. The service managers add its service's name, and one that runs
//! and has recorded nothing yet.

use std::{net::SocketAddr, path::Path};

use anyhow::Context as _;

use super::find::served_at;
use crate::{
    app::{
        daemon_http::{bridge_store, setup_listens_on},
        mcp_server,
    },
    daemon::{
        own_service::{NoService, OwnService},
        replaced_services::{self, Move},
        DaemonPaths, LAUNCHD_LABEL, SYSTEMD_UNIT,
    },
};

/// A server that accepts connections.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::app) struct Serving {
    /// Its service's, or its command where no known service runs it.
    pub(in crate::app) name: String,
    /// `None` for an older rho's, which recorded only that it runs.
    pub(in crate::app) address: Option<SocketAddr>,
    /// Whether devices and linked machines connect to it, not MCP clients.
    pub(in crate::app) bridge: bool,
    pid: Option<u32>,
}

/// What [`still_serving`] found.
#[derive(Debug, Default)]
pub(in crate::app) struct StillServing {
    pub(in crate::app) servers: Vec<Serving>,
    /// Why there may be more.
    pub(in crate::app) unsure: Option<anyhow::Error>,
}

/// The moves under way, whose services run on their own again once
/// [`super::decline`] gave them back. Blocking.
pub(in crate::app) fn under_way(paths: &DaemonPaths) -> anyhow::Result<Vec<Move>> {
    Ok(replaced_services::read(paths)?
        .unfinished()
        .cloned()
        .collect())
}

/// The servers of their own that accept connections for this rho home, after
/// the moves `under_way` before were given back. `daemon` is the pid of a
/// daemon that stopped listening, whose records may not say so yet. Changes
/// nothing. Blocking.
pub(in crate::app) fn still_serving(
    paths: &DaemonPaths,
    under_way: anyhow::Result<Vec<Move>>,
    daemon: Option<u32>,
) -> StillServing {
    let mut found = StillServing::default();
    found.add(bridges(&paths.state_dir));
    found.add(mcp_servers(&paths.home.join(mcp_server::watch::DIR)));
    found
        .servers
        .retain(|server| daemon.is_none() || server.pid != daemon);
    let under_way = under_way.unwrap_or_else(|error| {
        found.unsure = Some(error);
        Vec::new()
    });
    match OwnService::of(paths) {
        Ok(own) => found.name_services(&own, &under_way),
        // No old service that rho knows of runs there.
        Err(NoService::OtherHome | NoService::NoManager(_)) => {}
        #[cfg(debug_assertions)]
        Err(NoService::DebugBuild) => {}
        Err(error @ NoService::NoAccount(_)) => found.unsure = Some(error.into()),
    }
    found
}

impl StillServing {
    fn add(&mut self, servers: anyhow::Result<Vec<Serving>>) {
        match servers {
            Ok(servers) => self.servers.extend(servers),
            Err(error) => self.unsure = Some(error),
        }
    }

    /// Names each server that a service of `own`'s account runs, and adds the
    /// ones that recorded nothing yet, as they just started.
    fn name_services(&mut self, own: &OwnService, under_way: &[Move]) {
        for files in own.old_services() {
            let bridge = ![SYSTEMD_UNIT, LAUNCHD_LABEL].contains(&files.unit.as_str());
            let given_back = under_way.iter().find(|there| there.service == files.unit);
            let set_up_on = || setup_listens_on(&files).ok().flatten();
            let running = match files.running() {
                Ok(running) => running,
                Err(error) => {
                    self.unsure = Some(
                        anyhow::Error::new(error)
                            .context(format!("could not check {}", files.unit)),
                    );
                    None
                }
            };
            let pid = running.as_ref().and_then(|running| running.pid);
            let recorded = self.servers.iter_mut().find(|server| match pid {
                Some(pid) => server.pid == Some(pid),
                None => server.bridge && server.address.is_some() && server.address == set_up_on(),
            });
            if let Some(server) = recorded {
                server.address = server.address.or_else(set_up_on);
                server.name = files.unit;
            } else if let Some(there) = given_back {
                self.servers.push(Serving {
                    name: files.unit,
                    address: Some(there.address),
                    bridge,
                    pid,
                });
            } else if pid.is_some() {
                self.unsure = Some(anyhow::anyhow!(
                    "{} runs, but rho doesn't know where it listens",
                    files.unit
                ));
            }
        }
    }
}

/// The bridges that run, as they recorded themselves.
fn bridges(state_dir: &Path) -> anyhow::Result<Vec<Serving>> {
    let Some(recorded) = bridge_store::recorded(state_dir)? else {
        return Ok(Vec::new());
    };
    let bridge = |pid, address| Serving {
        name: "rho daemon serve --http".to_owned(),
        address,
        bridge: true,
        pid: Some(pid),
    };
    let listening = recorded
        .running()
        .map(|listener| bridge(listener.pid, Some(listener.address)));
    let earlier = recorded.running_earlier().map(|pid| bridge(pid, None));
    Ok(listening.chain(earlier).collect())
}

/// The MCP servers over HTTP that run, as they recorded themselves in `dir`.
fn mcp_servers(dir: &Path) -> anyhow::Result<Vec<Serving>> {
    let running = mcp_server::running_http(dir)?;
    anyhow::ensure!(
        running.unread == 0,
        "could not read the record of a running MCP server"
    );
    let servers = running.servers.into_iter().map(|server| {
        let address = served_at(&server.url).context("could not read an MCP server's address")?;
        Ok(Serving {
            name: "rho mcp serve --http".to_owned(),
            address: Some(address),
            bridge: false,
            pid: Some(server.pid),
        })
    });
    servers.collect()
}
