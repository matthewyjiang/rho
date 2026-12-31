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
//! second. Which other machines a grant reaches, and in which of their
//! folders, is its [`MachineReach`]: a grant held to some folders, which
//! name this machine's paths, reaches no other machine, and an MCP server
//! token reaches only the machines it names, in the folders it names on
//! each, and learns no other machine's name.

use std::{future::Future, path::Path, time::Duration};

use rho_protocol::{
    methods::{JobListQueried, Method},
    ClientEnvironment, ClientError, DaemonFeature, DaemonId, DaemonIdentity, FrameError,
    JobListQuery, JobState, JobSummary, SessionAddress, SessionId,
};

use super::{
    Caller, ControlError, Daemon, DaemonError, Grant, Holder, MachineReach, SessionControl,
};
use crate::app::mesh::{
    children::Heard,
    reach::MeshReach,
    supervisor::{LinkUnavailable, PeerLink},
};
use rho_other_agents::grant_limits::Workspaces;
use rho_sessions::app::session_address::Addressed;
use rho_sessions::session::handles;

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
// dead one down within 90 s; one no longer the link has no pings, and ends
// within 2 min (`supervisor/connection.rs`, `REPLACED_LIMIT`). A read of a
// linked machine's session waits as long for another reader of it to let go (`mesh::routes`): a `read`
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
    SessionId::new(handles::qualified(machine, session.as_str()))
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
    pub(super) fn peer(machine: &DaemonIdentity) -> Result<Self, ControlError> {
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

    /// Whether the daemon reached names `feature`.
    pub(super) async fn names(&self, feature: DaemonFeature) -> Result<bool, ControlError> {
        Ok(match self {
            Self::Local(daemon) => daemon.link().await?.names(feature),
            Self::Peer { link, .. } => link.client.daemon_features().contains(&feature),
        })
    }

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

    /// [`Self::request`], for an `M` that only reads: it gives way to the
    /// daemon's end ([`unless_ending`]).
    pub(super) async fn read<M: Method>(
        &self,
        params: &M::Params,
    ) -> Result<M::Result, ControlError> {
        match self {
            Self::Local(_) => self.request::<M>(params).await,
            Self::Peer { .. } => unless_ending(self.request::<M>(params)).await,
        }
    }

    /// The jobs that write one of `sessions`. An older daemon answers with
    /// others too.
    pub(super) async fn jobs_of(
        &self,
        sessions: impl Into<Vec<SessionId>>,
    ) -> Result<Vec<JobSummary>, ControlError> {
        let sessions = sessions.into();
        if sessions.is_empty() {
            // Refused once the daemon ends, as its list would be.
            return tokio::select! {
                biased;
                () = rho_daemon_link::daemon::ending_here() => Err(ControlError::Stopping),
                () = std::future::ready(()) => Ok(Vec::new()),
            };
        }
        let query = JobListQuery::of_sessions(sessions);
        Ok(self.read::<JobListQueried>(&query).await?.jobs)
    }

    /// Sends `M`, waiting on a linked machine for as long as its link
    /// lives: for a `new` or a prompt, which may take longer than
    /// [`PEER_TIMEOUT`] and starts work a timeout would not stop. A link
    /// that drops first leaves unknown whether that machine `did` what was
    /// asked ([`MachineError::Dropped`]).
    pub(super) async fn request_unbounded<M: Method>(
        &self,
        params: &M::Params,
        did: &'static str,
    ) -> Result<M::Result, ControlError> {
        match self {
            Self::Local(daemon) => Ok(daemon.request::<M>(params).await?),
            Self::Peer { machine, link, .. } => match link.client.request::<M>(params).await {
                Ok(answered) => Ok(answered),
                Err(
                    ClientError::Closed
                    | ClientError::Frame(FrameError::Io(_) | FrameError::Stalled { .. }),
                ) => Err(MachineError::Dropped {
                    machine: machine.name.clone(),
                    did,
                }
                .into()),
                Err(error) => Err(error.into()),
            },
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
    /// or steer: another machine's takes one with no session here as
    /// [`sessionless`] says.
    pub(super) fn sender(&self, caller: &Caller) -> Sender {
        match (self, &caller.session) {
            (Self::Local(_), session) => Sender::Here(session.clone()),
            (Self::Peer { reach, .. }, Some(session)) => Sender::There(SessionAddress::new(
                reach.this.identity().id,
                session.clone(),
            )),
            (Self::Peer { .. }, None) => sessionless(caller),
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

/// `reading`, from a linked machine, unless this daemon is asked to end
/// first: it waits for the calls it took, and a machine that went quiet
/// would hold it up. Never for what changes something there, which would
/// leave unknown whether it did.
pub(super) async fn unless_ending<T>(
    reading: impl Future<Output = Result<T, ControlError>>,
) -> Result<T, ControlError> {
    tokio::select! {
        biased;
        read = reading => read,
        () = rho_daemon_link::daemon::ending_here() => Err(ControlError::Stopping),
    }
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
    #[error("{holder} {}; give it `--machine {machine}` (`rho mcp token rotate`)", reaches_list(.reaches))]
    Token {
        holder: Holder,
        machine: String,
        /// The other machines it reaches, as it names them.
        reaches: Vec<String>,
    },
    #[error("only a session starts sessions on {machine}; this caller has none here")]
    NoStarter { machine: String },
    #[error(transparent)]
    Unavailable(#[from] LinkUnavailable),
    #[error("{machine}'s rho is too old for this machine to search its history; update rho there")]
    NoHistory { machine: String },
    #[error("{machine} did not answer within {} s; it may be asleep or its link down", .after.as_secs())]
    TimedOut { machine: String, after: Duration },
    #[error("the link to {machine} dropped before it answered, so whether it {did} is unknown; once {machine} is back, `list` with `machine` {machine:?} shows its sessions")]
    Dropped { machine: String, did: &'static str },
    #[error("session {session} on {machine} is busy: another call is reading it, or still letting it go; try again in a moment")]
    Busy { machine: String, session: SessionId },
}

fn linked_list(linked: &[String]) -> String {
    match linked {
        [] => "none".to_owned(),
        linked => linked.join(", "),
    }
}

fn reaches_list(reaches: &[String]) -> String {
    match reaches {
        [] => "reaches no other machine".to_owned(),
        reaches => format!("reaches only {} of the other machines", reaches.join(", ")),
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
        let Some((machine, id)) = handles::split_qualified(session.as_str()) else {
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
            Target::Peer(machine) => Reached::peer(machine),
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
        // A link first: a linked machine may share this one's name, and
        // results name its sessions by its link's. A caller learns nothing
        // of a machine its grant does not reach.
        // Until the links are read no name is settled: a linked machine
        // may share this one's, or be the one a token names by its id.
        let found = reach
            .links
            .lookup(machine)
            .map_err(MachineError::from)?
            .filter(|peer| names(&caller.grant, peer));
        let Some(peer) = found else {
            if machine == this.name {
                return Ok(Target::Local);
            }
            if let Some(refused) = unnamed(&caller.grant, machine) {
                return Err(refused.into());
            }
            return Err(MachineError::Unknown {
                machine: machine.to_owned(),
                linked: reach
                    .links
                    .machines()
                    .into_iter()
                    .filter(|linked| names(&caller.grant, linked))
                    .map(|linked| linked.name)
                    .collect(),
            }
            .into());
        };
        permit_peer(reach, caller, peer)
    }

    /// How results name the session at `address`: bare when it is this
    /// machine's, else qualified by what this machine calls its machine,
    /// or its daemon's id when it calls it nothing, or `caller`'s grant
    /// does not reach it, so it learns no name of a machine it does not
    /// reach.
    pub(super) fn shown_address(&self, caller: &Caller, address: &SessionAddress) -> SessionId {
        let Some(reach) = MeshReach::get() else {
            return qualified(address.machine.as_str(), &address.session);
        };
        if address.machine == reach.this.identity().id {
            return address.session.clone();
        }
        let name = reach
            .links
            .find(address.machine.as_str())
            .filter(|peer| names(&caller.grant, peer))
            .map_or_else(|| address.machine.to_string(), |peer| peer.name);
        qualified(&name, &address.session)
    }
}

/// Who `caller`, with no session on this machine, is to another machine's
/// daemon: this machine, via its MCP server token's holder, which may start
/// sessions there; else nobody, who starts none there.
fn sessionless(caller: &Caller) -> Sender {
    match &caller.grant.holder {
        Holder::Token(name) => Sender::Machine {
            holder: name.clone(),
        },
        Holder::Local(_) | Holder::Session(_) => Sender::Nobody,
    }
}

/// Whether `caller` can start no session on another machine: it has no
/// session here, and another machine takes it as nobody ([`sessionless`]).
pub(super) fn starts_nothing_there(caller: &Caller) -> bool {
    caller.session.is_none() && matches!(sessionless(caller), Sender::Nobody)
}

/// Whether the grant reaches linked machine `peer`, so it may learn its
/// name: a token only the machines it names.
pub(super) fn names(grant: &Grant, peer: &DaemonIdentity) -> bool {
    match &grant.machines {
        MachineReach::Scoped => true,
        MachineReach::Named(named) => named.keys().any(|name| is_called(peer, name)),
    }
}

/// Why a token may not reach `machine`, as a call names it, when it
/// names no such machine; `None` for a grant that may name any.
fn unnamed(grant: &Grant, machine: &str) -> Option<MachineError> {
    let MachineReach::Named(named) = &grant.machines else {
        return None;
    };
    (!named.contains_key(machine)).then(|| MachineError::Token {
        holder: grant.holder.clone(),
        machine: machine.to_owned(),
        reaches: named.keys().cloned().collect(),
    })
}

/// The folders the grant reaches on linked machine `peer`, or why it
/// reaches none there.
pub(super) fn folders_on(grant: &Grant, peer: &DaemonIdentity) -> Result<Workspaces, MachineError> {
    match &grant.machines {
        MachineReach::Scoped => match grant.scope.workspaces {
            Workspaces::Any => Ok(Workspaces::Any),
            Workspaces::Only(_) => Err(MachineError::Folders {
                machine: peer.name.clone(),
            }),
        },
        MachineReach::Named(named) => named
            .iter()
            .filter(|(name, _)| is_called(peer, name))
            .map(|(_, folders)| folders.clone())
            .reduce(|both, folders| both.union(&folders))
            .ok_or_else(|| MachineError::Token {
                holder: grant.holder.clone(),
                machine: peer.name.clone(),
                reaches: named.keys().cloned().collect(),
            }),
    }
}

impl Target {
    /// The caller as a call it makes on `target` holds it: on a linked
    /// machine, its grant reaches the folders it reaches there, or none
    /// when it reaches none there, which the router refuses first.
    pub(super) fn caller<'a>(&self, caller: &'a Caller) -> std::borrow::Cow<'a, Caller> {
        let Target::Peer(peer) = self else {
            return std::borrow::Cow::Borrowed(caller);
        };
        let mut there = caller.clone();
        there.grant.scope.workspaces =
            folders_on(&caller.grant, peer).unwrap_or_else(|_| Workspaces::Only(Vec::new()));
        std::borrow::Cow::Owned(there)
    }
}

/// Whether linked machine `peer` goes by `name`: its link's name, or its
/// daemon's id.
fn is_called(peer: &DaemonIdentity, name: &str) -> bool {
    peer.name == name || peer.id.as_str() == name
}

/// Linked machine `peer`, for `caller`: refused to a caller a linked
/// machine's line stamped, or whose grant does not reach it.
pub(super) fn permit_peer(
    reach: &MeshReach,
    caller: &Caller,
    peer: DaemonIdentity,
) -> Result<Target, ControlError> {
    if let Some(origin) = &caller.grant.scope.origin {
        return Err(MachineError::Origin {
            origin: machine_called(reach, origin),
            machine: peer.name,
        }
        .into());
    }
    folders_on(&caller.grant, &peer)?;
    Ok(Target::Peer(peer))
}

/// `path`, a workspace on another machine, which resolves it and says
/// whether it is one: refused here only when no system would take it.
pub(super) fn elsewhere(path: &Path) -> Result<&Path, ControlError> {
    if !rho_other_agents::paths::may_be_plain_absolute(path) {
        return Err(ControlError::Invalid(format!(
            "workspace {} is not a plain absolute path; name the folder on that machine from its root, with no `..`",
            path.display()
        )));
    }
    Ok(path)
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
