//! Which servers of their own still accept connections, for `rho daemon
//! service off`: a person who shuts others out must hear of each that rho
//! left alone.
//!
//! What each server records as it listens says so, whichever way it was
//! started. The service managers add its service's name, and one that runs
//! and has recorded nothing yet.

use std::{net::SocketAddr, path::Path};

use super::find::served_at;
use crate::{
    app::{
        daemon_http::{bridge_store, setup_listens_on},
        mcp_server,
    },
    daemon::{
        own_service::{NoService, OwnService},
        replaced_services::{self, Move},
        DaemonPaths, ServiceFiles,
    },
};

/// A server that accepts connections.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::app) struct Serving {
    /// Its service's, or its command where no known service runs it.
    pub(in crate::app) name: String,
    /// `None` where its record does not say, as an older rho's.
    pub(in crate::app) address: Option<SocketAddr>,
    /// Whether devices and linked machines connect to it, not MCP clients.
    pub(in crate::app) bridge: bool,
    pid: Option<u32>,
}

/// What [`still_serving`] found.
#[derive(Debug, Default)]
pub(in crate::app) struct StillServing {
    pub(in crate::app) servers: Vec<Serving>,
    /// Whether the daemon recorded that it listens, too.
    pub(in crate::app) daemon: bool,
    /// Why there may be more.
    pub(in crate::app) unsure: Vec<anyhow::Error>,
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
/// the moves `under_way` before were given back. `daemon` is the pid of the
/// daemon that runs. Changes nothing. Blocking.
pub(in crate::app) fn still_serving(
    paths: &DaemonPaths,
    under_way: anyhow::Result<Vec<Move>>,
    daemon: Option<u32>,
) -> StillServing {
    let mut found = StillServing::default();
    let under_way = under_way.unwrap_or_else(|error| {
        found.unsure.push(error);
        Vec::new()
    });
    let bridges = bridges(&paths.state_dir).unwrap_or_else(|error| {
        found.unsure.push(error);
        Vec::new()
    });
    let mcp_servers = found.mcp_servers(&paths.home.join(mcp_server::watch::DIR));
    let (own, servers): (Vec<Serving>, Vec<Serving>) = bridges
        .into_iter()
        .chain(mcp_servers)
        .partition(|server| daemon.is_some() && server.pid == daemon);
    found.daemon = !own.is_empty();
    found.servers = servers;
    match OwnService::of(paths) {
        Ok(own) => {
            for files in own.old_services() {
                let given_back = under_way.iter().find(|there| there.service == files.unit);
                found.name_service(files, given_back);
            }
        }
        // No old service that rho knows of runs there.
        Err(NoService::OtherHome | NoService::NoManager(_)) => {}
        #[cfg(debug_assertions)]
        Err(NoService::DebugBuild) => {}
        Err(error @ NoService::NoAccount(_)) => found.unsure.push(error.into()),
    }
    found
}

impl StillServing {
    /// The MCP servers over HTTP that run, as they recorded themselves in
    /// `dir`.
    fn mcp_servers(&mut self, dir: &Path) -> Vec<Serving> {
        let running = match mcp_server::running_http(dir) {
            Ok(running) => running,
            Err(error) => {
                self.unsure.push(error);
                return Vec::new();
            }
        };
        if running.unread > 0 {
            self.unsure.push(anyhow::anyhow!(
                "could not read the record of a running MCP server"
            ));
        }
        let servers = running.servers.into_iter().map(|server| Serving {
            name: "rho mcp serve --http".to_owned(),
            address: served_at(&server.url),
            bridge: false,
            pid: Some(server.pid),
        });
        servers.collect()
    }

    /// Has the server that the service of `files` runs go by its name. One
    /// that just started and recorded nothing yet is `given_back`, or serves
    /// nobody knows where.
    fn name_service(&mut self, files: ServiceFiles, given_back: Option<&Move>) {
        let set_up_on = setup_listens_on(&files).ok().flatten();
        let running = files.running().unwrap_or_else(|error| {
            let error = anyhow::Error::new(error);
            self.unsure
                .push(error.context(format!("could not check {}", files.unit)));
            None
        });
        let recorded = running.as_ref().and_then(|running| {
            self.servers.iter_mut().find(|server| match running.pid {
                Some(pid) => server.pid == Some(pid),
                // Task Scheduler names no process.
                None => server.bridge && server.address.is_some() && server.address == set_up_on,
            })
        });
        if let Some(server) = recorded {
            server.address = server.address.or(set_up_on);
            server.name = files.unit;
        } else if let Some(there) = given_back {
            self.servers.push(Serving {
                bridge: !files.runs_mcp_server(),
                name: files.unit,
                address: Some(there.address),
                pid: None,
            });
        } else if running.is_some_and(|running| running.pid.is_some()) {
            self.unsure.push(anyhow::anyhow!(
                "{} runs, but rho doesn't know where it listens",
                files.unit
            ));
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
