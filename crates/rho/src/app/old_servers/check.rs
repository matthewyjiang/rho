//! Whether the daemon can serve an old server's address in its place without
//! anyone noticing, from what was found of both. Whatever could differ
//! afterwards is a reason to leave the server alone.

use std::{net::SocketAddr, path::PathBuf};

use rho_providers::credentials::CredentialStoreBackend;

use super::{note::Note, takeover::Ready};
use crate::{
    app::{
        daemon_listen::record::{ListenRecord, Serves},
        mcp_server::Settings,
    },
    client_variables,
    daemon::{own_service::Standing, replaced_services::ReplacedServices, RunningService},
    workspace::ProjectTrusts,
};

/// An old server that runs.
pub(super) struct OldServer {
    /// Its service's, or its command where no known service started it.
    pub(super) name: String,
    pub(super) address: SocketAddr,
    /// How its known service runs it.
    pub(super) service: Result<RunningService, NoService>,
    /// None from an older rho.
    pub(super) noted: Option<Noted>,
}

/// Why no known service is said to run a server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum NoService {
    /// None does.
    Unknown,
    /// One of them may: what its manager or its file says did not read.
    Unchecked,
}

pub(super) struct Noted {
    pub(super) note: Note,
    /// Whether it runs the file the daemon runs.
    pub(super) this_rho: bool,
}

/// The daemon and its machine, which every old server is held against.
pub(super) struct Machine {
    /// Where the daemon listens already.
    pub(super) record: Option<ListenRecord>,
    /// The daemon's own store, for a record that names none.
    pub(super) own_store: CredentialStoreBackend,
    /// Whether the user's services run on once they log out.
    pub(super) lingers: bool,
    /// What a person had rho's service be.
    pub(super) standing: Standing,
    /// The unit of a person's own that runs the daemon.
    pub(super) other_unit: Option<String>,
    /// Which services this rho tried to take the place of, and gave up.
    pub(super) replaced: ReplacedServices,
}

/// Why an old server is left as it is, as a person reads it.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub(super) enum Reason {
    #[error("no known service started it")]
    NoKnownService,
    #[error("rho could not check its service")]
    Unchecked,
    #[error("it runs an older rho; restart it")]
    OlderRho,
    #[error("it uses a setting rho can't take over: {0}")]
    Setting(String),
    #[error("its service file is a link")]
    Linked,
    #[error("its service is not enabled")]
    NotEnabled,
    #[error("it runs another rho: {}", .0.display())]
    OtherRho(PathBuf),
    #[error("it sets {0}")]
    Trusts(&'static str),
    #[error("it uses another credential store")]
    OtherStore,
    #[error("its name or limits differ from rho's own MCP server")]
    OtherTerms,
    #[error("lingering is off")]
    LingeringOff,
    #[error("rho's service is off")]
    ServiceOff,
    #[error("rho runs from your own {0}")]
    OtherUnit(String),
    #[cfg_attr(
        not(windows),
        expect(dead_code, reason = "only Windows blocks by program")
    )]
    #[error("Windows Firewall blocks {}", .0.display())]
    Firewall(PathBuf),
    #[error("rho could not listen on {0}: {1}")]
    NotListening(SocketAddr, String),
    /// Why this rho could not take its place when it tried.
    #[error("{0}")]
    Tried(String),
}

/// What every address of the daemon shares, once one is served.
struct Shared {
    store: Option<CredentialStoreBackend>,
    mcp: Option<Settings>,
}

/// How the daemon would take the place of each of `servers`, together with all
/// before it that it can, or why it is left as it is.
pub(super) fn check(servers: &[OldServer], machine: &Machine) -> Vec<Result<Ready, Reason>> {
    // One without addresses still says which store the tokens are in.
    let store = |record: &ListenRecord| {
        let own = (!record.addresses.is_empty()).then_some(machine.own_store);
        record.credential_store.or(own)
    };
    let record = machine.record.as_ref();
    let mut shared = Shared {
        store: record.and_then(store),
        mcp: record
            .filter(|record| record.serves(Serves::mcp))
            .map(|record| record.mcp.clone()),
    };
    servers
        .iter()
        .map(|server| check_one(server, machine, &mut shared))
        .collect()
}

fn check_one(server: &OldServer, machine: &Machine, shared: &mut Shared) -> Result<Ready, Reason> {
    let service = server.service.as_ref().map_err(|none| match none {
        NoService::Unknown => Reason::NoKnownService,
        NoService::Unchecked => Reason::Unchecked,
    })?;
    let Noted { note, this_rho } = server.noted.as_ref().ok_or(Reason::OlderRho)?;
    if service.linked {
        return Err(Reason::Linked);
    }
    if let Some(setting) = &service.foreign_setting {
        return Err(Reason::Setting(setting.clone()));
    }
    if !service.starts_itself {
        return Err(Reason::NotEnabled);
    }
    if !this_rho {
        return Err(Reason::OtherRho(note.program.clone()));
    }
    // The daemon's own clients would not get what the service trusts.
    let trusts = ProjectTrusts::read(|name| {
        let environment = note.listen.environment.as_ref()?;
        client_variables::find(environment.iter(), name).map(str::to_owned)
    });
    if let Some(variable) = trusts.variables_beyond(ProjectTrusts::UNTRUSTED).first() {
        return Err(Reason::Trusts(variable));
    }
    let store = note.credential_store().ok_or(Reason::OtherStore)?;
    if shared.store.is_some_and(|shared| shared != store) {
        return Err(Reason::OtherStore);
    }
    let serves_mcp = note.listen.serves.mcp();
    if serves_mcp && shared.mcp.as_ref().is_some_and(|mcp| *mcp != note.mcp) {
        return Err(Reason::OtherTerms);
    }
    if !machine.lingers {
        return Err(Reason::LingeringOff);
    }
    match &machine.standing {
        Standing::Open => {}
        Standing::Off => return Err(Reason::ServiceOff),
        Standing::ByHand { unit } => return Err(Reason::OtherUnit(unit.clone())),
    }
    if let Some(unit) = &machine.other_unit {
        return Err(Reason::OtherUnit(unit.clone()));
    }
    let address = server.address;
    let names = |record: &ListenRecord| {
        record
            .addresses
            .iter()
            .any(|there| there.address == address)
    };
    if machine.record.as_ref().is_some_and(names) {
        let why = "rho was to listen there already".to_owned();
        return Err(Reason::NotListening(address, why));
    }
    if let Some(reason) = machine.replaced.failure(&server.name) {
        return Err(Reason::Tried(reason.to_owned()));
    }
    shared.store = Some(store);
    if serves_mcp {
        shared.mcp = Some(note.mcp.clone());
    }
    Ok(Ready {
        service: server.name.clone(),
        listen: note.listen.clone(),
        store,
        mcp: note.mcp.clone(),
    })
}

#[cfg(test)]
#[path = "check_tests.rs"]
mod tests;
