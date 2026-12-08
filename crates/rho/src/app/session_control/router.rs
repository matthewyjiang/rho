//! Where a call goes: this machine's daemon, or a linked machine's over its
//! live link (`docs/mesh.md`). Every action resolves its machine here and
//! sends through the one [`Reached`] it gets back, so the same code runs a
//! call on either.
//!
//! A call names another machine by `machine` (`new`, `list`) or by a
//! qualified session id, `<machine>:<id>`; a bare id is this machine's.
//! The machine is a linked machine's name, as `rho machines` lists it, or
//! its daemon's id; one that names this machine is this machine. Results
//! name another machine's sessions qualified the same way.
//!
//! Only a session of the daemon that keeps the links reaches them
//! ([`MeshReach`]); `rho mcp serve` reaches this machine alone. A caller
//! whose line a linked machine started (its scope carries an origin) uses
//! sessions on this machine only, so a link is never chained through a
//! second; and a grant held to some folders, which name this machine's
//! paths, reaches no other machine.

use std::{future::Future, time::Duration};

use rho_protocol::{
    methods::Method, ClientError, DaemonId, DaemonIdentity, SessionAddress, SessionId,
};

use super::{Caller, ControlError, Daemon, DaemonError, SessionControl};
use crate::{
    app::mesh::{
        addressed::Addressed,
        reach::MeshReach,
        supervisor::{LinkUnavailable, PeerLink},
    },
    caller_context::Workspaces,
};

/// The longest session control waits for a linked machine to answer a
/// request, past which the machine is taken for unreachable for this call:
/// a `list` of every machine so lists the rest, never hanging on one.
//
// As long as the supervisor waits for a linked machine to answer what it
// tells it (`mesh::supervisor::TELL_TIMEOUT`): the far daemon answers a job
// list or a page of its catalog from memory and its index within
// milliseconds (`catalog::titles` measured 10 ms for a workspace's 51
// sessions), plus a relayed round trip of a few hundred. A `new`, which
// may fetch a worktree's branch for 30 s first, waits for the link instead,
// whose pings take a dead one down within 90 s.
pub(super) const PEER_TIMEOUT: Duration = Duration::from_secs(10);

/// The machine a call goes to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Target {
    Local,
    Peer(DaemonIdentity),
}

/// A session a call names, on its machine: `session` is its id there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Routed {
    pub(super) target: Target,
    pub(super) session: SessionId,
}

impl Routed {
    /// The session as results name it: bare on this machine, qualified on
    /// another.
    pub(super) fn shown(&self) -> SessionId {
        match &self.target {
            Target::Local => self.session.clone(),
            Target::Peer(machine) => qualified(&machine.name, &self.session),
        }
    }

    /// The session's address, when it is another machine's.
    pub(super) fn address(&self) -> Option<SessionAddress> {
        match &self.target {
            Target::Local => None,
            Target::Peer(machine) => Some(SessionAddress::new(
                machine.id.clone(),
                self.session.clone(),
            )),
        }
    }

    /// The session as a holder's session cap counts it; `None` for an id
    /// no session of this machine could have, which starts nothing.
    pub(super) fn addressed(&self) -> Option<Addressed> {
        match self.address() {
            Some(address) => Some(Addressed::There(address)),
            None => rho_sdk::SessionId::from_string(self.session.as_str())
                .ok()
                .map(Addressed::Here),
        }
    }
}

/// Session `session` of the machine called `machine`, as results name it.
pub(super) fn qualified(machine: &str, session: &SessionId) -> SessionId {
    SessionId::new(format!("{machine}:{session}"))
}

/// A daemon a call reached: this machine's, or a linked machine's live
/// connection.
pub(super) enum Reached<'a> {
    Local(&'a Daemon),
    Peer {
        machine: DaemonIdentity,
        link: PeerLink,
    },
}

impl Reached<'_> {
    /// Sends `M`, waiting at most [`PEER_TIMEOUT`] for a linked machine.
    pub(super) async fn request<M: Method>(
        &self,
        params: &M::Params,
    ) -> Result<M::Result, ControlError> {
        match self {
            Self::Local(daemon) => Ok(daemon.request::<M>(params).await?),
            Self::Peer { machine, link } => {
                within_timeout(&machine.name, link.client.request::<M>(params))
                    .await?
                    .map_err(|error| ControlError::Daemon(DaemonError::Request(error)))
            }
        }
    }

    /// Sends `M`, waiting on a linked machine for as long as its link
    /// lives: for a `new`, which may take longer than [`PEER_TIMEOUT`].
    pub(super) async fn request_unbounded<M: Method>(
        &self,
        params: &M::Params,
    ) -> Result<M::Result, ControlError> {
        match self {
            Self::Local(daemon) => Ok(daemon.request::<M>(params).await?),
            Self::Peer { link, .. } => Ok(link.client.request::<M>(params).await?),
        }
    }

    /// The machine it is.
    pub(super) fn target(&self) -> Target {
        match self {
            Self::Local(_) => Target::Local,
            Self::Peer { machine, .. } => Target::Peer(machine.clone()),
        }
    }
}

/// `answer`, unless linked machine `machine` takes over [`PEER_TIMEOUT`].
pub(super) async fn within_timeout<T>(
    machine: &str,
    answer: impl Future<Output = Result<T, ClientError>>,
) -> Result<Result<T, ClientError>, ControlError> {
    tokio::time::timeout(PEER_TIMEOUT, answer)
        .await
        .map_err(|_elapsed| {
            ControlError::Machine(MachineError::TimedOut {
                machine: machine.to_owned(),
                after: PEER_TIMEOUT,
            })
        })
}

/// Why a call cannot go to the machine it names.
#[derive(Debug, thiserror::Error)]
pub(crate) enum MachineError {
    #[error("{named} names machine {machine:?}, but only a session of the rho daemon reaches other machines")]
    NoLinks { named: String, machine: String },
    #[error("no machine linked with this one is called {machine:?}; linked: {}", linked_list(.linked))]
    Unknown {
        machine: String,
        linked: Vec<String>,
    },
    #[error("this session's work was started from {origin}, so it uses sessions on this machine only, never on {machine}")]
    Origin { origin: String, machine: String },
    #[error("a grant limited to folders reaches this machine's sessions only, never {machine}'s")]
    Folders { machine: String },
    #[error(transparent)]
    Unavailable(#[from] LinkUnavailable),
    #[error("{machine} did not answer within {} s; it may be asleep or its link down", .after.as_secs())]
    TimedOut { machine: String, after: Duration },
}

fn linked_list(linked: &[String]) -> String {
    match linked {
        [] => "none".to_owned(),
        linked => linked.join(", "),
    }
}

impl SessionControl {
    /// The machine `machine` names for `caller`: this one when it names
    /// none.
    pub(super) fn machine(
        &self,
        caller: &Caller,
        machine: Option<&str>,
    ) -> Result<Target, ControlError> {
        let Some(machine) = machine else {
            return Ok(Target::Local);
        };
        self.machine_named(caller, machine, machine)
    }

    /// The session `session` names for `caller`: a qualified id names its
    /// machine, a bare one this machine's.
    pub(super) fn routed(
        &self,
        caller: &Caller,
        session: &SessionId,
    ) -> Result<Routed, ControlError> {
        let Some((machine, id)) = split(session) else {
            return Ok(Routed {
                target: Target::Local,
                session: session.clone(),
            });
        };
        Ok(Routed {
            target: self.machine_named(caller, machine, session.as_str())?,
            session: SessionId::new(id),
        })
    }

    /// The daemon `target` is, for `caller`: a linked machine's only while
    /// its link is up, else why not, at once.
    pub(super) fn reached(
        &self,
        caller: &Caller,
        target: &Target,
    ) -> Result<Reached<'_>, ControlError> {
        match target {
            Target::Local => Ok(Reached::Local(self.daemon_for(caller.daemon))),
            Target::Peer(machine) => {
                let reach = MeshReach::get().ok_or_else(|| MachineError::NoLinks {
                    named: machine.name.clone(),
                    machine: machine.name.clone(),
                })?;
                let link = reach.links.link(&machine.id).map_err(MachineError::from)?;
                Ok(Reached::Peer {
                    machine: machine.clone(),
                    link,
                })
            }
        }
    }

    /// The machine `machine`, which `named` names, for `caller`.
    fn machine_named(
        &self,
        caller: &Caller,
        machine: &str,
        named: &str,
    ) -> Result<Target, ControlError> {
        let no_links = || MachineError::NoLinks {
            named: named.to_owned(),
            machine: machine.to_owned(),
        };
        let reach = MeshReach::get().ok_or_else(no_links)?;
        let this = reach.this.identity();
        if machine == this.name || machine == this.id.as_str() {
            return Ok(Target::Local);
        }
        let Some(peer) = reach.links.find(machine) else {
            return Err(MachineError::Unknown {
                machine: machine.to_owned(),
                linked: reach
                    .links
                    .machines()
                    .into_iter()
                    .map(|linked| linked.name)
                    .collect(),
            }
            .into());
        };
        let scope = &caller.grant.scope;
        if let Some(origin) = &scope.origin {
            return Err(MachineError::Origin {
                origin: machine_called(reach, origin),
                machine: peer.name,
            }
            .into());
        }
        if let Workspaces::Only(_) = scope.workspaces {
            return Err(MachineError::Folders { machine: peer.name }.into());
        }
        Ok(Target::Peer(peer))
    }

    /// How results name the session at `address`: bare when it is this
    /// machine's, else qualified by what this machine calls its machine,
    /// or its daemon's id when it calls it nothing.
    pub(super) fn shown_address(&self, address: &SessionAddress) -> SessionId {
        let Some(reach) = MeshReach::get() else {
            return qualified(address.machine.as_str(), &address.session);
        };
        if address.machine == reach.this.identity().id {
            return address.session.clone();
        }
        qualified(&machine_called(reach, &address.machine), &address.session)
    }
}

/// What this machine calls the machine `id`: its link's name, or the id.
fn machine_called(reach: &MeshReach, id: &DaemonId) -> String {
    reach
        .links
        .find(id.as_str())
        .map_or_else(|| id.to_string(), |machine| machine.name)
}

/// A qualified id's machine and id, split at its last `:`; `None` for a
/// bare id. Session ids hold no `:`, so a machine name may.
fn split(session: &SessionId) -> Option<(&str, &str)> {
    session
        .as_str()
        .rsplit_once(':')
        .filter(|(machine, id)| !machine.is_empty() && !id.is_empty())
}

#[cfg(test)]
#[path = "router_tests.rs"]
mod tests;
