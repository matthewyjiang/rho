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
//! Only a caller of the daemon that keeps the links reaches them
//! ([`MeshReach`]): its sessions, and `rho mcp serve`, whose calls it runs;
//! a core in another process reaches this machine alone. A caller with no
//! session there reaches another machine as an outside agent of this one,
//! by its holder's name ([`Sender::Machine`]). A caller
//! whose line a linked machine started (its scope carries an origin) uses
//! sessions on this machine only, so a link is never chained through a
//! second; a grant held to some folders, which name this machine's
//! paths, reaches no other machine; and neither does an MCP server token,
//! which names no machine it may reach, so a call a hub forwards with one
//! never goes on over a link either.

use std::{future::Future, time::Duration};

use rho_protocol::{
    methods::Method, ClientEnvironment, ClientError, DaemonId, DaemonIdentity, JobState,
    SessionAddress, SessionId,
};

use super::{Caller, ControlError, Daemon, DaemonError, Holder, SessionControl};
use crate::{
    app::mesh::{
        addressed::{self, Addressed},
        children::Heard,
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
// may fetch a worktree's branch for 30 s first, and a prompt, which may
// reopen its session first, wait for the link instead, whose pings take a
// dead one down within 90 s. A read of a linked machine's session waits
// as long for another reader of it to let go (`mesh::routes`): a `read`
// does within an answer's time; a call behind a `wait` is told it is busy.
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
    SessionId::new(addressed::qualified(machine, session.as_str()))
}

impl Target {
    /// The name of the linked machine it is; `None` for this one.
    pub(super) fn machine_name(&self) -> Option<&str> {
        match self {
            Self::Local => None,
            Self::Peer(machine) => Some(&machine.name),
        }
    }
}

/// A daemon a call reached: this machine's, or a linked machine's live
/// connection, with the reach of the daemon that keeps the link.
pub(super) enum Reached<'a> {
    Local(&'a Daemon),
    Peer {
        machine: DaemonIdentity,
        link: PeerLink,
        reach: &'static MeshReach,
    },
}

/// Who sends a call, as the daemon a call reached takes it.
pub(super) enum Sender {
    /// This machine's daemon: the calling session, by id, if any.
    Here(Option<SessionId>),
    /// Another machine's: the calling session, by its address.
    There(SessionAddress),
    /// Another machine's, with no calling session but an outside agent's
    /// holder, an MCP server token, here: the other machine takes it as
    /// this machine's, via the token, so it may start sessions there
    /// (`rho_protocol::MachineStarter`). Only a linked machine's daemon is
    /// a [`Reached::Peer`], so only it gets this.
    Machine { holder: String },
    /// Another machine's, with no calling session and no holder to name:
    /// the other machine takes it as this machine's, and refuses it a
    /// start.
    Nobody,
}

impl Reached<'_> {
    /// Sends `M`, waiting at most [`PEER_TIMEOUT`] for a linked machine.
    pub(super) async fn request<M: Method>(
        &self,
        params: &M::Params,
    ) -> Result<M::Result, ControlError> {
        match self {
            Self::Local(daemon) => Ok(daemon.request::<M>(params).await?),
            Self::Peer { machine, link, .. } => {
                within_timeout(&machine.name, link.client.request::<M>(params))
                    .await?
                    .map_err(|error| ControlError::Daemon(DaemonError::Request(error)))
            }
        }
    }

    /// Sends `M`, waiting on a linked machine for as long as its link
    /// lives: for a `new` or a prompt, which may take longer than
    /// [`PEER_TIMEOUT`] and starts work a timeout would not stop.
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

    /// The environment a session `caller` starts or prompts here runs with:
    /// the caller's, its context passed down, on this machine; on another,
    /// none, as that machine's daemon gives its sessions its own.
    pub(super) fn environment_for(&self, caller: &Caller) -> ClientEnvironment {
        match self {
            Self::Local(_) => SessionControl::child_environment(caller),
            Self::Peer { .. } => ClientEnvironment::default(),
        }
    }

    /// Who `caller` is, as this daemon takes the sender of a `new`, prompt
    /// or steer. Another machine takes one with no session here as this
    /// machine, via its holder, only from a token ([`starts_nothing_there`]).
    pub(super) fn sender(&self, caller: &Caller) -> Sender {
        match (self, &caller.session) {
            (Self::Local(_), session) => Sender::Here(session.clone()),
            (Self::Peer { reach, .. }, Some(session)) => Sender::There(SessionAddress::new(
                reach.this.identity().id,
                session.clone(),
            )),
            (Self::Peer { .. }, None) => match &caller.grant.holder {
                Holder::Token(name) => Sender::Machine {
                    holder: name.clone(),
                },
                Holder::Local(_) | Holder::Session(_) => Sender::Nobody,
            },
        }
    }

    /// Records what a call heard of `session`, a session here, when it is a
    /// remote child of this machine's sessions.
    pub(super) fn heard(
        &self,
        session: &SessionId,
        title: Option<String>,
        state: Option<JobState>,
    ) {
        let Self::Peer { machine, reach, .. } = self else {
            return;
        };
        reach.children.heard(
            &SessionAddress::new(machine.id.clone(), session.clone()),
            Heard {
                machine: Some(machine.name.clone()),
                title,
                state,
            },
        );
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
    #[error("{named} names machine {machine:?}, but only the rho daemon reaches other machines")]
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
    #[error("an MCP server token reaches this machine's sessions only, never {machine}'s")]
    Token { machine: String },
    #[error("only a session starts sessions on {machine}; this caller has none here")]
    NoStarter { machine: String },
    #[error(transparent)]
    Unavailable(#[from] LinkUnavailable),
    #[error("{machine} did not answer within {} s; it may be asleep or its link down", .after.as_secs())]
    TimedOut { machine: String, after: Duration },
    #[error("session {session} on {machine} is busy: another call is reading it, or still letting it go; try again in a moment")]
    Busy { machine: String, session: SessionId },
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
        let Some((machine, id)) = addressed::split_qualified(session.as_str()) else {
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

    /// The daemon `target` is: a linked machine's only while its link is
    /// up, else why not, at once.
    pub(super) fn reached(&self, target: &Target) -> Result<Reached<'_>, ControlError> {
        match target {
            Target::Local => Ok(Reached::Local(&self.daemon)),
            Target::Peer(machine) => {
                let reach = MeshReach::get().ok_or_else(|| MachineError::NoLinks {
                    named: machine.name.clone(),
                    machine: machine.name.clone(),
                })?;
                let link = reach.links.link(&machine.id).map_err(MachineError::from)?;
                Ok(Reached::Peer {
                    machine: machine.clone(),
                    link,
                    reach,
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
        if machine == this.id.as_str() {
            return Ok(Target::Local);
        }
        // A token that reaches no other machine learns none of their names
        // either.
        if let Some(refused) = token_refused(caller, machine) {
            if machine == this.name {
                return Ok(Target::Local);
            }
            return Err(refused.into());
        }
        // A link first: a linked machine may share this one's name, and
        // results name its sessions by its link's.
        let Some(peer) = reach.links.find(machine) else {
            if machine == this.name {
                return Ok(Target::Local);
            }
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
        permit_peer(reach, caller, peer)
    }

    /// How results name the session at `address`: bare when it is this
    /// machine's, else qualified by what this machine calls its machine,
    /// or its daemon's id when it calls it nothing. To a token that
    /// reaches no other machine, always by its daemon's id, so it learns no
    /// machine's name.
    pub(super) fn shown_address(&self, caller: &Caller, address: &SessionAddress) -> SessionId {
        let named = token_refused(caller, "").is_none();
        let Some(reach) = MeshReach::get() else {
            return qualified(address.machine.as_str(), &address.session);
        };
        if address.machine == reach.this.identity().id {
            return address.session.clone();
        }
        if !named {
            return qualified(address.machine.as_str(), &address.session);
        }
        qualified(&machine_called(reach, &address.machine), &address.session)
    }
}

/// Whether `caller` can start no session on another machine: it has no
/// session here, and holds no token another machine could take this one
/// as the starter via, as a stdio server's caller.
pub(super) fn starts_nothing_there(caller: &Caller) -> bool {
    match (&caller.session, &caller.grant.holder) {
        (Some(_), _) | (None, Holder::Token(_)) => false,
        (None, Holder::Local(_) | Holder::Session(_)) => true,
    }
}

/// Why `caller`, an MCP server token's holder, may not reach `machine`, or
/// any other machine: its folders, which every token's grant names, are
/// this machine's paths, so it reaches none until a token names the
/// machines it reaches. A call a hub forwards, which a token makes, so
/// never goes on over a link.
pub(super) fn token_refused(caller: &Caller, machine: &str) -> Option<MachineError> {
    match (&caller.grant.holder, &caller.grant.scope.workspaces) {
        (Holder::Token(_), Workspaces::Only(_)) => Some(MachineError::Token {
            machine: machine.to_owned(),
        }),
        (Holder::Token(_), Workspaces::Any) | (Holder::Local(_) | Holder::Session(_), _) => None,
    }
}

/// Linked machine `peer`, for `caller`: refused to a caller a linked
/// machine's line stamped, or whose grant is limited to folders.
pub(super) fn permit_peer(
    reach: &MeshReach,
    caller: &Caller,
    peer: DaemonIdentity,
) -> Result<Target, ControlError> {
    let scope = &caller.grant.scope;
    if let Some(origin) = &scope.origin {
        return Err(MachineError::Origin {
            origin: machine_called(reach, origin),
            machine: peer.name,
        }
        .into());
    }
    if let Some(refused) = token_refused(caller, &peer.name) {
        return Err(refused.into());
    }
    if let Workspaces::Only(_) = scope.workspaces {
        return Err(MachineError::Folders { machine: peer.name }.into());
    }
    Ok(Target::Peer(peer))
}

/// What this machine calls the machine `id`: its link's name, or the id.
fn machine_called(reach: &MeshReach, id: &DaemonId) -> String {
    reach
        .links
        .find(id.as_str())
        .map_or_else(|| id.to_string(), |machine| machine.name)
}

#[cfg(test)]
#[path = "router_tests.rs"]
mod tests;
