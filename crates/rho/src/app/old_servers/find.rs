//! Which old servers run, and which known service runs each.

use std::net::SocketAddr;

use super::{
    check::{NoService, Noted, OldServer},
    note::{self, Note},
};
use crate::{
    app::{
        daemon_http::{bridge_store, setup_listens_on},
        mcp_server,
    },
    daemon::{own_service::OwnService, DaemonPaths, RunningService, ServiceFiles},
    daemon_service,
};

/// A known service that runs.
struct KnownService {
    name: String,
    running: RunningService,
    /// Where `rho daemon bridge setup` had it listen, which tells its server
    /// apart where its manager names no process.
    set_up_on: Option<SocketAddr>,
}

/// The old servers that run on the rho home of `paths`, a bridge before an MCP
/// server. Changes nothing. Blocking.
pub(super) fn find(paths: &DaemonPaths, own: &OwnService) -> anyhow::Result<Vec<OldServer>> {
    let mut services = Vec::new();
    let mut unknown = NoService::Unknown;
    for files in own.old_services().iter().rev() {
        match known(files) {
            Ok(service) => services.extend(service),
            Err(error) => {
                tracing::warn!(service = %files.unit, error = %format!("{error:#}"), "could not check an older rho service");
                unknown = NoService::Unchecked;
            }
        }
    }
    let notes = note::read_all(&paths.state_dir)?
        .into_iter()
        .map(|note| Noted {
            this_rho: daemon_service::is_this_rho(&note.program),
            note,
        })
        .collect();
    Ok(pair(services, notes, unknown, |service| {
        recorded(paths, service)
    }))
}

/// The service of `files`, if it runs.
fn known(files: &ServiceFiles) -> anyhow::Result<Option<KnownService>> {
    let Some(running) = files.running()? else {
        return Ok(None);
    };
    Ok(Some(KnownService {
        set_up_on: match running.pid {
            Some(_) => None,
            None => setup_listens_on(files)?,
        },
        name: files.unit.clone(),
        running,
    }))
}

/// Each of `services` with its server's note, then the servers none of them
/// runs, whose service is `unknown`.
///
/// A service whose server left no note is on an older rho, or it serves
/// another rho home: `recorded` says where it listens for this one, if it
/// does.
fn pair(
    services: Vec<KnownService>,
    mut notes: Vec<Noted>,
    unknown: NoService,
    recorded: impl Fn(&KnownService) -> Option<SocketAddr>,
) -> Vec<OldServer> {
    let mut servers = Vec::new();
    for service in services {
        let runs = |note: &Note| match service.running.pid {
            Some(pid) => note.pid == pid,
            None => service.set_up_on == Some(note.listen.address),
        };
        let noted = notes
            .iter()
            .position(|noted| runs(&noted.note))
            .map(|at| notes.remove(at));
        let address = match &noted {
            Some(noted) => Some(noted.note.listen.address),
            None => recorded(&service),
        };
        let Some(address) = address else { continue };
        servers.push(OldServer {
            name: service.name,
            address,
            service: Ok(service.running),
            noted,
        });
    }
    servers.extend(notes.into_iter().map(|noted| {
        let serves_mcp = noted.note.listen.serves.mcp();
        let command = if serves_mcp {
            "rho mcp serve --http"
        } else {
            "rho daemon serve --http"
        };
        OldServer {
            name: command.to_owned(),
            address: noted.note.listen.address,
            service: Err(unknown),
            noted: Some(noted),
        }
    }));
    servers
}

/// Where the server of `service` listens for this rho home, as every rho that
/// left no note recorded for its daemon.
fn recorded(paths: &DaemonPaths, service: &KnownService) -> Option<SocketAddr> {
    let bridges = bridge_store::recorded(&paths.state_dir).ok().flatten();
    let Some(pid) = service.running.pid else {
        return service.set_up_on.filter(|address| {
            bridges.is_some_and(|bridges| bridges.listening_on(*address).is_some())
        });
    };
    if let Some(address) = bridges.and_then(|bridges| bridges.address_of(pid)) {
        return Some(address);
    }
    let dir = paths.home.join(mcp_server::watch::DIR);
    let servers = mcp_server::running_http(&dir).ok()?.servers;
    served_at(&servers.into_iter().find(|server| server.pid == pid)?.url)
}

/// The address of the MCP server that recorded `url`.
pub(super) fn served_at(url: &str) -> Option<SocketAddr> {
    url.strip_prefix("http://")?
        .strip_suffix(mcp_server::ENDPOINT)?
        .parse()
        .ok()
}

#[cfg(test)]
#[path = "find_tests.rs"]
mod tests;
