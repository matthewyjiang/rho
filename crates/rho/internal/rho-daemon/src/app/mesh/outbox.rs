//! What this machine owes each linked machine: the notices it owes that
//! machine's sessions (`rho/mesh/notices`, `docs/mesh.md`), how a turn of
//! a session here that a session there started or prompted ended, a
//! question it may answer, a session that stopped without the report it
//! owed; and the commands it owes that machine itself ([`PeerCommand`]).
//!
//! A session's job records whom each turn owes, as for a starter on this
//! machine (`daemon_host::jobs`); when that is another machine's session,
//! the daemon hands the notice to this outbox ([`Outbox::append`]), which
//! keeps it on disk, numbered in order, and the job stops keeping it. Each
//! live link pushes its machine's notices one at a time, in order, as they
//! come and as the link comes up ([`Outbox::drain`]), and drops each once
//! that machine answers that it kept it. Nothing is sent while the link is
//! down, and nothing polls: a notice waits on disk for the next link.
//!
//! So each notice is told exactly once: the far machine keeps a notice
//! before it answers, and takes none numbered at or below the last it
//! kept, so one sent again after a restart, or a dropped answer, changes
//! nothing there; and a notice handed over again, as by a restart between
//! keeping it here and the job letting go, is kept once, by what it is of
//! ([`Outbox::append`]'s key).
//!
//! It also keeps the commands this machine owes each linked machine
//! ([`PeerCommand`]), such as unlinking a machine this one removed from
//! every machine, or revoking a device ([`Outbox::command`]): each is sent
//! once that machine is connected and its rho takes it, again after a
//! refusal or no answer, and dropped once it answers. A command changes
//! nothing sent twice, so it needs no number. Commands go beside the
//! notices, each at its own pace, so a command refused holds up no notice,
//! nor a notice a command; and one refused is sent again only after the
//! others owed, so it holds up no other command either.
//!
//! Notices and commands live in one file in the daemon's state directory,
//! rewritten whole on each change. They are bounded by the link, not by a
//! count: those of a machine no longer linked are dropped, and logged, as
//! the links are read ([`Outbox::keep_only`]), and none are kept for one,
//! but a command a person must hear was never done
//! ([`OnceUnlinked::Kept`]): it is marked unlinked, never sent, and kept
//! until a person dismisses it ([`Outbox::dismiss`]). Its numbers go on
//! rising should the two link again, so a far machine that missed the
//! unlink, and kept the last number it took, still takes the next; only
//! numbers used up to the highest start over.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use rho_protocol::{
    methods::MeshNotices, Client, ClientError, DaemonFeature, DaemonId, DaemonIdentity, ErrorCode,
    MeshNotice, MeshNoticeEvent, MeshNoticesParams, SessionId,
};
use serde::{Deserialize, Serialize};
use tokio::sync::Notify;

use super::{
    peer_command::{OnceUnlinked, PeerCommand, COMMAND_TIMEOUT},
    store::LinkId,
};
use rho_atomic_file::state_file;

/// The file's name in the daemon's state directory.
const FILE: &str = "mesh-outbox.json";

/// The longest a push waits for the far machine to answer before it is
/// sent again.
//
// As long as the supervisor waits for a linked machine to answer what it
// tells it (`supervisor::TELL_TIMEOUT`): the far daemon keeps a notice in
// one small file write, within milliseconds, plus a relayed round trip of
// a few hundred.
const SEND_TIMEOUT: Duration = Duration::from_secs(10);

/// The first wait before sending a notice or command the far machine
/// refused again, doubled after each refusal up to [`MAX_RETRY`].
//
// The supervisor's dial backoff (`supervisor::MIN_BACKOFF`): a refusal is
// the far daemon failing to save, which a moment may fix.
const MIN_RETRY: Duration = Duration::from_secs(2);

/// The longest wait between two sends of a refused notice or command
/// (`supervisor::MAX_BACKOFF`).
const MAX_RETRY: Duration = Duration::from_secs(60);

/// The notices and commands owed to every linked machine. Cloning shares
/// them.
#[derive(Clone)]
pub(crate) struct Outbox(Arc<Inner>);

struct Inner {
    path: PathBuf,
    state: Mutex<State>,
    /// Told whenever a notice becomes ready to send, or a command is kept.
    ready: Notify,
}

struct State {
    /// What the file keeps, by machine.
    boxes: BTreeMap<DaemonId, PeerBox>,
    /// The machines linked now, once the links were first read: notices
    /// for any other are dropped. `None` until then, as at a start, when
    /// each notice is kept until the links are read.
    linked: Option<HashSet<DaemonId>>,
    /// Why the commands owed each connected machine aren't getting there,
    /// as its latest connection answered; forgotten as a new one drains.
    stalls: HashMap<DaemonId, Stalls>,
    /// The number the next connection to drain takes, so one replaced
    /// tells nothing of the connection that replaced it.
    next_drain: u64,
}

/// How a connection's machine answered the commands it is owed.
struct Stalls {
    /// The connection's number ([`State::next_drain`]).
    drain: u64,
    /// Those its rho refused as calls it doesn't know: not sent again on
    /// this connection.
    unknown_there: Vec<PeerCommand>,
    /// Those it refused, or didn't answer, and why, until done, the one
    /// refused longest ago first: each is sent again only after every
    /// other command owed.
    refused: Vec<(PeerCommand, String)>,
}

impl State {
    /// How machine `machine` answered its commands over connection
    /// `drain`, unless a later connection replaced it.
    fn stalls_of(&self, machine: &DaemonId, drain: u64) -> Option<&Stalls> {
        self.stalls
            .get(machine)
            .filter(|stalls| stalls.drain == drain)
    }

    /// [`Self::stalls_of`], to change.
    fn stalls_of_mut(&mut self, machine: &DaemonId, drain: u64) -> Option<&mut Stalls> {
        self.stalls
            .get_mut(machine)
            .filter(|stalls| stalls.drain == drain)
    }
}

impl Stalls {
    /// `command` was refused, or not answered, last, as `why` says.
    fn note_refused(&mut self, command: PeerCommand, why: String) {
        self.refused.retain(|(refused, _)| *refused != command);
        self.refused.push((command, why));
    }
}

/// Why a command owed to a connected machine, whose hello says it takes
/// it, isn't getting there, as its connection answered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum CommandStall {
    /// It refused the call as one it doesn't know: sent again on the next
    /// connection.
    NotTaken,
    /// It refused the last try, or didn't answer it, as the message says;
    /// sent again after a wait.
    Refused(String),
}

/// One machine's notices and commands, as the file keeps them.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct PeerBox {
    /// The number the next notice takes, from 1.
    next: u64,
    /// The notices it has yet to keep, in order.
    pending: Vec<Entry>,
    /// The commands it has yet to answer. A file an earlier rho wrote has
    /// none, and one that reads this file leaves them out.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    commands: Vec<StoredCommand>,
}

/// A command as the file keeps it: one a later rho wrote, which this one
/// does not know, is kept as it is, never sent, until its machine is
/// unlinked.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
enum StoredCommand {
    Known(OwedCommand),
    Other(serde_json::Value),
}

impl StoredCommand {
    fn known(&self) -> Option<&OwedCommand> {
        match self {
            Self::Known(owed) => Some(owed),
            Self::Other(_) => None,
        }
    }
}

/// A command owed to one machine.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct OwedCommand {
    #[serde(flatten)]
    pub(crate) command: PeerCommand,
    /// What this machine called the machine it is owed to when it was
    /// owed, for once it is no longer linked.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(crate) owed_to: String,
    /// Unix seconds when the machine was found unlinked before it
    /// answered, for one kept so ([`OnceUnlinked::Kept`]): it is never
    /// sent, and stays until a person dismisses it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) unlinked: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Entry {
    /// What the notice is of, which a notice handed over again names too.
    key: String,
    notice: MeshNotice,
    /// Whether it may be sent: only once whatever kept it before let go
    /// ([`Outbox::append`]), so nothing kept twice is ever sent. Every
    /// notice the file holds may be, as the daemon hands notices over
    /// again as it starts.
    #[serde(skip, default = "ready")]
    ready: bool,
}

fn ready() -> bool {
    true
}

/// A notice to hand over, of session `about` of this machine, for session
/// `to` of the machine it is owed to.
pub(crate) struct Owed {
    /// What the notice is of, so one handed over again is kept once.
    pub(crate) key: String,
    pub(crate) to: SessionId,
    pub(crate) about: SessionId,
    pub(crate) name: Option<String>,
    pub(crate) event: MeshNoticeEvent,
}

impl Outbox {
    /// The notices and commands kept in `state_dir`, read now. A file that
    /// cannot be read is logged and set aside, rather than stop the daemon:
    /// what it held is lost, and the next turns' notices are kept anew.
    pub(crate) fn load(state_dir: &Path) -> Self {
        let path = state_dir.join(FILE);
        let boxes = match state_file::read(&path, "what is owed to machines") {
            Ok(boxes) => boxes,
            Err(error) => {
                tracing::warn!(target: "rho_coding_agent::app::mesh::outbox",
                    error = %format!("{error:#}"),
                    path = %path.display(),
                    "could not read the notices and commands owed to linked machines; owing none"
                );
                BTreeMap::new()
            }
        };
        Self(Arc::new(Inner {
            path,
            state: Mutex::new(State {
                boxes,
                linked: None,
                stalls: HashMap::new(),
                next_drain: 0,
            }),
            ready: Notify::new(),
        }))
    }

    /// Keeps `owed` for machine `machine`, unless a notice of the same key
    /// waits already, then runs `handed`, which lets go of what kept it
    /// before, and only then sends it. A notice for a machine not linked is
    /// dropped, and logged, and `handed` still runs: nothing could ever
    /// deliver it. Returns whether it was kept; one this machine could not
    /// save, or number, as a machine that took numbers up to the highest
    /// leaves none, is not, and `handed` does not run: a turn's end or a
    /// stop, which its job keeps, is handed over again as the daemon next
    /// starts, but a question, which nothing else keeps, is dropped.
    pub(crate) fn append(&self, machine: &DaemonId, owed: Owed, handed: impl FnOnce()) -> bool {
        let added = {
            let mut state = self.state();
            if state
                .linked
                .as_ref()
                .is_some_and(|linked| !linked.contains(machine))
            {
                drop(state);
                tracing::info!(target: "rho_coding_agent::app::mesh::outbox", daemon = %machine, key = %owed.key, "dropped a notice owed to a machine no longer linked");
                handed();
                return false;
            }
            let peer = state.boxes.entry(machine.clone()).or_default();
            if peer.pending.iter().any(|entry| entry.key == owed.key) {
                None
            } else {
                let seq = peer.next.max(1);
                let Some(next) = seq.checked_add(1) else {
                    tracing::warn!(target: "rho_coding_agent::app::mesh::outbox", daemon = %machine, seq, "could not number a notice owed to a linked machine, which took numbers up to the highest: its numbers in mesh-outbox.json start over once the two are unlinked; a turn's end or stop is handed over again as the daemon next starts, a question is dropped");
                    return false;
                };
                peer.next = next;
                peer.pending.push(Entry {
                    key: owed.key.clone(),
                    notice: MeshNotice::new(seq, owed.to, owed.about, owed.name, owed.event),
                    ready: false,
                });
                if let Err(error) = self.save(&state) {
                    tracing::warn!(target: "rho_coding_agent::app::mesh::outbox", error = %format!("{error:#}"), daemon = %machine, "could not save a notice owed to a linked machine; a turn's end or stop is handed over again as the daemon next starts, a question is dropped");
                    let peer = state.boxes.get_mut(machine).expect("kept above");
                    peer.pending.pop();
                    peer.next = seq;
                    return false;
                }
                Some(owed.key)
            }
        };
        handed();
        // By its key, which no other notice waiting has: a renumbering
        // meanwhile may have changed its number.
        if let Some(key) = added {
            if let Some(entry) = self
                .state()
                .boxes
                .get_mut(machine)
                .and_then(|peer| peer.pending.iter_mut().find(|entry| entry.key == key))
            {
                entry.ready = true;
            }
            self.0.ready.notify_waiters();
        }
        true
    }

    /// Keeps `command` for each of `machines`, in place of the same command
    /// ([`PeerCommand::same_as`]) kept for one already, to send once each
    /// is connected. Nothing is kept unless all of it was saved.
    pub(crate) fn command(
        &self,
        machines: &[DaemonIdentity],
        command: &PeerCommand,
    ) -> anyhow::Result<()> {
        let mut state = self.state();
        let before = state.boxes.clone();
        for machine in machines {
            let peer = state.boxes.entry(machine.id.clone()).or_default();
            peer.commands.retain(|kept| {
                !kept
                    .known()
                    .is_some_and(|kept| kept.command.same_as(command))
            });
            peer.commands.push(StoredCommand::Known(OwedCommand {
                command: command.clone(),
                owed_to: machine.name.clone(),
                unlinked: None,
            }));
        }
        if let Err(error) = self.save(&state) {
            state.boxes = before;
            return Err(error);
        }
        drop(state);
        self.0.ready.notify_waiters();
        Ok(())
    }

    /// Every command this rho knows that a machine has yet to answer, by
    /// machine, with those kept once their machine was unlinked.
    pub(crate) fn commands(&self) -> Vec<(DaemonId, OwedCommand)> {
        self.state()
            .boxes
            .iter()
            .flat_map(|(machine, peer)| {
                peer.commands
                    .iter()
                    .filter_map(StoredCommand::known)
                    .map(|owed| (machine.clone(), owed.clone()))
            })
            .collect()
    }

    /// Forgets each command `dismissed` picks that machine `machine` was
    /// unlinked before answering, as a person dismissed it: whether one
    /// was kept. One still owed stays.
    pub(crate) fn dismiss(
        &self,
        machine: &DaemonId,
        dismissed: impl Fn(&PeerCommand) -> bool,
    ) -> anyhow::Result<bool> {
        let mut state = self.state();
        let before = state.boxes.clone();
        let Some(peer) = state.boxes.get_mut(machine) else {
            return Ok(false);
        };
        let count = peer.commands.len();
        peer.commands.retain(|kept| {
            !kept
                .known()
                .is_some_and(|owed| owed.unlinked.is_some() && dismissed(&owed.command))
        });
        if peer.commands.len() == count {
            return Ok(false);
        }
        if let Err(error) = self.save(&state) {
            state.boxes = before;
            return Err(error);
        }
        Ok(true)
    }

    /// Why `command`, owed to connected machine `machine`, isn't getting
    /// there, if its connection said.
    pub(crate) fn stall(&self, machine: &DaemonId, command: &PeerCommand) -> Option<CommandStall> {
        let state = self.state();
        let stalls = state.stalls.get(machine)?;
        if stalls.unknown_there.contains(command) {
            return Some(CommandStall::NotTaken);
        }
        stalls
            .refused
            .iter()
            .find(|(refused, _)| refused == command)
            .map(|(_, why)| CommandStall::Refused(why.clone()))
    }

    /// Drops each command this machine took back by linking again since
    /// ([`PeerCommand::taken_back`]), as `links` names the link kept with
    /// each machine linked here now, logging each.
    pub(crate) fn drop_taken_back(&self, links: &HashMap<DaemonId, LinkId>) {
        let mut state = self.state();
        let mut changed = false;
        for (machine, peer) in &mut state.boxes {
            peer.commands.retain(|kept| {
                let Some(command) = kept.known().map(|owed| &owed.command) else {
                    return true;
                };
                let taken_back = command.taken_back(links);
                if taken_back {
                    tracing::info!(target: "rho_coding_agent::app::mesh::outbox", daemon = %machine, ?command, "dropped a command owed to a linked machine, as this machine linked again since");
                    changed = true;
                }
                !taken_back
            });
        }
        if !changed {
            return;
        }
        if let Err(error) = self.save(&state) {
            tracing::warn!(target: "rho_coding_agent::app::mesh::outbox", error = %format!("{error:#}"), "could not save the commands owed to linked machines");
        }
    }

    /// Keeps notices only for `linked`, the machines linked now, dropping
    /// and logging those of every other: from then on, a notice for a
    /// machine not among them is dropped as it comes. Each machine's
    /// numbers go on where they were, so one that missed the unlink never
    /// takes a new notice for one it took; numbers used up to the highest,
    /// which [`Self::append`] refuses to go past, start over. Their
    /// commands are dropped too, but those a person must hear of
    /// ([`OnceUnlinked::Kept`]), which are marked unlinked at `now`.
    pub(crate) fn keep_only(&self, linked: HashSet<DaemonId>, now: u64) {
        let mut state = self.state();
        let mut changed = false;
        state.boxes.retain(|machine, peer| {
            if linked.contains(machine) {
                return true;
            }
            if !peer.pending.is_empty() {
                let dropped = std::mem::take(&mut peer.pending).len();
                tracing::info!(target: "rho_coding_agent::app::mesh::outbox", daemon = %machine, dropped, "dropped the notices owed to a machine no longer linked");
                changed = true;
            }
            peer.commands.retain_mut(|kept| match kept {
                StoredCommand::Known(owed)
                    if owed.command.once_unlinked() == OnceUnlinked::Kept =>
                {
                    if owed.unlinked.is_none() {
                        tracing::warn!(target: "rho_coding_agent::app::mesh::outbox", machine = %owed.owed_to, daemon = %machine, command = ?owed.command, "a machine was unlinked before it did a command it was owed; kept until a person dismisses it");
                        owed.unlinked = Some(now);
                        changed = true;
                    }
                    true
                }
                dropped => {
                    tracing::info!(target: "rho_coding_agent::app::mesh::outbox", daemon = %machine, ?dropped, "dropped a command owed to a machine no longer linked");
                    changed = true;
                    false
                }
            });
            if peer.next == u64::MAX {
                changed = true;
                // Kept for its commands alone, its notices start over.
                peer.next = 0;
                return !peer.commands.is_empty();
            }
            true
        });
        state.linked = Some(linked);
        if !changed {
            return;
        }
        if let Err(error) = self.save(&state) {
            tracing::warn!(target: "rho_coding_agent::app::mesh::outbox", error = %format!("{error:#}"), "could not save the notices owed to linked machines");
        }
    }

    /// Pushes machine `machine`'s notices and commands over `client`, its
    /// live link, as they come, dropping each once the machine answered;
    /// returns only once the connection ends.
    pub(crate) async fn drain(&self, machine: DaemonId, client: Arc<Client>) {
        tokio::select! {
            () = self.drain_notices(&machine, &client) => {}
            () = self.drain_commands(&machine, &client) => {}
        }
    }

    /// Pushes machine `machine`'s notices over `client`, in order, dropping
    /// each once the machine kept it; returns once the connection ends. A
    /// notice the machine refuses, or does not answer, is sent again after
    /// a wait.
    async fn drain_notices(&self, machine: &DaemonId, client: &Client) {
        let mut retry = MIN_RETRY;
        // Whether the last answer had the notices numbered again, which an
        // honest machine never needs twice in a row.
        let mut renumbered = false;
        loop {
            let ready = self.0.ready.notified();
            tokio::pin!(ready);
            ready.as_mut().enable();
            let Some(notice) = self.next(machine) else {
                ready.await;
                continue;
            };
            let seq = notice.seq;
            let params = MeshNoticesParams::new(vec![notice]);
            match tokio::time::timeout(SEND_TIMEOUT, client.request::<MeshNotices>(&params)).await {
                // Kept there, as an answer says even of one it kept before,
                // unless it took a later number already: the two are out of
                // step, as after this file was lost, and the notices still
                // owed go again past it.
                Ok(Ok(answer)) if answer.through > seq => {
                    if !renumbered && self.renumber(machine, answer.through) {
                        renumbered = true;
                        continue;
                    }
                    tracing::warn!(target: "rho_coding_agent::app::mesh::outbox", daemon = %machine, through = answer.through, seq, "a linked machine answered a notice numbered past what it took as taking later ones; sending it again after a wait");
                }
                Ok(Ok(_)) => {
                    renumbered = false;
                    retry = MIN_RETRY;
                    self.kept(machine, seq);
                    continue;
                }
                Ok(Err(error @ ClientError::Rpc { .. })) => {
                    tracing::info!(target: "rho_coding_agent::app::mesh::outbox", daemon = %machine, %error, "a linked machine refused a notice; sending it again after a wait");
                }
                // The connection ended, or will: the next one drains.
                Ok(Err(_)) => return,
                Err(_) => {
                    tracing::info!(target: "rho_coding_agent::app::mesh::outbox", daemon = %machine, "a linked machine did not answer a notice within SEND_TIMEOUT ({SEND_TIMEOUT:?}); sending it again after a wait");
                }
            }
            tokio::time::sleep(retry).await;
            retry = (retry * 2).min(MAX_RETRY);
        }
    }

    /// Sends machine `machine` the commands its rho takes over `client`,
    /// dropping each once the machine did it; returns once the connection
    /// ends. A command the machine refuses, or does not answer, is sent
    /// again after a wait; one its rho turns out not to know waits for the
    /// next connection, as rho there may be updated by then.
    async fn drain_commands(&self, machine: &DaemonId, client: &Client) {
        let drain = self.start_drain(machine);
        let mut retry = MIN_RETRY;
        loop {
            let ready = self.0.ready.notified();
            tokio::pin!(ready);
            ready.as_mut().enable();
            let Some(command) = self.next_command(machine, drain, client.daemon_features()) else {
                ready.await;
                continue;
            };
            let sent = command.send(client);
            match tokio::time::timeout(COMMAND_TIMEOUT, sent).await {
                // Done there, though a later rho there may answer it in a
                // form this one can't read.
                Ok(Ok(()) | Err(ClientError::DecodeResult { .. })) => {
                    retry = MIN_RETRY;
                    self.command_done(machine, drain, &command);
                    continue;
                }
                Ok(Err(ClientError::Rpc { error, .. }))
                    if matches!(
                        error.error_code(),
                        Some(ErrorCode::MethodNotFound | ErrorCode::NotForLinkedMachines)
                    ) =>
                {
                    tracing::info!(target: "rho_coding_agent::app::mesh::outbox", daemon = %machine, %error, ?command, "a linked machine's rho does not take a command it named; sending it on the next connection");
                    self.record_stall(machine, drain, |stalls| {
                        stalls.unknown_there.push(command);
                    });
                    continue;
                }
                Ok(Err(ClientError::Rpc { error, .. })) => {
                    tracing::info!(target: "rho_coding_agent::app::mesh::outbox", daemon = %machine, %error, ?command, "a linked machine refused a command; sending it again after a wait");
                    self.record_stall(machine, drain, |stalls| {
                        stalls.note_refused(command, error.message);
                    });
                }
                // The connection ended, or will: the next one sends it.
                Ok(Err(_)) => return,
                Err(_) => {
                    tracing::info!(target: "rho_coding_agent::app::mesh::outbox", daemon = %machine, ?command, "a linked machine did not answer a command within COMMAND_TIMEOUT ({COMMAND_TIMEOUT:?}); sending it again after a wait");
                    let why = format!("no answer within {} seconds", COMMAND_TIMEOUT.as_secs());
                    self.record_stall(machine, drain, |stalls| stalls.note_refused(command, why));
                }
            }
            tokio::time::sleep(retry).await;
            retry = (retry * 2).min(MAX_RETRY);
        }
    }

    /// Machine `machine`'s first notice ready to send.
    fn next(&self, machine: &DaemonId) -> Option<MeshNotice> {
        let state = self.state();
        let first = state.boxes.get(machine)?.pending.first()?;
        first.ready.then(|| first.notice.clone())
    }

    /// Numbers a new connection to machine `machine` draining its
    /// commands, forgetting how the one before answered.
    fn start_drain(&self, machine: &DaemonId) -> u64 {
        let mut state = self.state();
        let drain = state.next_drain;
        state.next_drain += 1;
        let stalls = Stalls {
            drain,
            unknown_there: Vec::new(),
            refused: Vec::new(),
        };
        state.stalls.insert(machine.clone(), stalls);
        drain
    }

    /// The command to send machine `machine` next over connection
    /// `drain`, whose rho names `features`: the first still owed that it
    /// takes, but those it refused as unknown on this connection, and
    /// those it refused or didn't answer only once there is no other, the
    /// one refused longest ago first.
    fn next_command(
        &self,
        machine: &DaemonId,
        drain: u64,
        features: &BTreeSet<DaemonFeature>,
    ) -> Option<PeerCommand> {
        let state = self.state();
        let stalls = state.stalls_of(machine, drain);
        let unknown_there = stalls.map_or(&[][..], |stalls| &stalls.unknown_there);
        let refused = stalls.map_or(&[][..], |stalls| &stalls.refused);
        // Not refused first, as kept, then by how long ago each was: the
        // first of the least is the one sent.
        let turn = |command: &PeerCommand| {
            refused
                .iter()
                .position(|(refused, _)| refused == command)
                .map_or(0, |at| at + 1)
        };
        state
            .boxes
            .get(machine)?
            .commands
            .iter()
            .filter_map(StoredCommand::known)
            .filter(|owed| owed.unlinked.is_none())
            .map(|owed| &owed.command)
            .filter(|command| command.taken_by(features) && !unknown_there.contains(command))
            .min_by_key(|command| turn(command))
            .cloned()
    }

    /// Records how machine `machine` answered a command over connection
    /// `drain`, as `change` says, unless a later connection replaced it.
    fn record_stall(&self, machine: &DaemonId, drain: u64, change: impl FnOnce(&mut Stalls)) {
        if let Some(stalls) = self.state().stalls_of_mut(machine, drain) {
            change(stalls);
        }
    }

    /// Machine `machine` answered `command` over connection `drain`: it is
    /// owed no more, though it was found unlinked meanwhile.
    fn command_done(&self, machine: &DaemonId, drain: u64, command: &PeerCommand) {
        let mut state = self.state();
        if let Some(stalls) = state.stalls_of_mut(machine, drain) {
            stalls.refused.retain(|(refused, _)| refused != command);
        }
        let Some(peer) = state.boxes.get_mut(machine) else {
            return;
        };
        let before = peer.commands.len();
        peer.commands
            .retain(|kept| kept.known().map(|owed| &owed.command) != Some(command));
        if peer.commands.len() == before {
            return;
        }
        tracing::info!(target: "rho_coding_agent::app::mesh::outbox", daemon = %machine, ?command, "a linked machine did a command it was owed");
        if let Err(error) = self.save(&state) {
            tracing::warn!(target: "rho_coding_agent::app::mesh::outbox", error = %format!("{error:#}"), daemon = %machine, "could not save that a linked machine did a command; it is sent again, which changes nothing");
        }
    }

    /// Numbers machine `machine`'s notices from past `through`, the highest
    /// it took, which this machine's numbers fell behind; whether it could,
    /// which it can't past the highest number.
    fn renumber(&self, machine: &DaemonId, through: u64) -> bool {
        let mut state = self.state();
        let Some(peer) = state.boxes.get_mut(machine) else {
            return false;
        };
        let count = peer.pending.len() as u64;
        // Short of the highest number, so the next notice's own next one
        // can still be counted.
        let Some(next) = through
            .checked_add(1)
            .and_then(|first| first.checked_add(count))
            .filter(|next| *next < u64::MAX)
        else {
            return false;
        };
        for (seq, entry) in (through + 1..).zip(peer.pending.iter_mut()) {
            entry.notice.seq = seq;
        }
        peer.next = next;
        tracing::warn!(target: "rho_coding_agent::app::mesh::outbox", daemon = %machine, through, "a linked machine took later notices than this one owes it; numbering them past those");
        if let Err(error) = self.save(&state) {
            tracing::warn!(target: "rho_coding_agent::app::mesh::outbox", error = %format!("{error:#}"), daemon = %machine, "could not save the notices owed to a linked machine, numbered again");
        }
        true
    }

    /// Machine `machine` kept its notices numbered through `through`.
    fn kept(&self, machine: &DaemonId, through: u64) {
        let mut state = self.state();
        let Some(peer) = state.boxes.get_mut(machine) else {
            return;
        };
        let before = peer.pending.len();
        peer.pending.retain(|entry| entry.notice.seq > through);
        if peer.pending.len() == before {
            return;
        }
        if let Err(error) = self.save(&state) {
            tracing::warn!(target: "rho_coding_agent::app::mesh::outbox", error = %format!("{error:#}"), daemon = %machine, "could not save that a linked machine kept a notice; it is sent again, and kept once");
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Writes `state` to the file, under its lock, so writes land in
    /// order.
    fn save(&self, state: &State) -> anyhow::Result<()> {
        state_file::write(&self.0.path, &state.boxes)
    }
}

#[cfg(test)]
#[path = "outbox_tests.rs"]
mod tests;
