//! Rho's subagents as ACP v2 child sessions.
//!
//! A subagent the `agent` tool starts is background work of its parent
//! session, which [`super::background`] announces with a `subagent_update`
//! on the parent before the first `state_update` that lists it. A subagent
//! on Rho's runtime writes its own session, and the daemon streams a run's
//! session while it runs (`rho/session/observe`), so this module relays
//! that stream to the host as the child's own updates, under the child's
//! session id:
//!
//! - the child's `cwd` and `additionalDirectories`, which the observe
//!   answers with, on the parent's `subagent_update` before anything of
//!   the child's, and its options (its model among them) as its
//!   `config_option_update`, each `select` limited to its current value,
//!   since a host may not set a child's options;
//! - the task the parent gave it as a `session_message` from the parent,
//!   not a user message;
//! - its messages, thoughts and tool calls as any session's;
//! - its state as its own `state_update`, each one mirrored as the `state`
//!   of the parent's `subagent_update` before the next.
//!
//! The relay owns a child's state: the background list's finalization of a
//! child with a session only withdraws its `cancel` capability
//! ([`super::background::changes`]). A run that ends before the relay
//! could observe it, or whose stream ends without saying how, ends as the
//! parent's background list says it did ([`Subagents::ended`]). A relay
//! that loses the daemon reports the child `unknown`.
//!
//! A session the parent started with the `sessions` tool is a child too,
//! announced when the call that started it links it, and relayed the same
//! way ([`ChildKind::Started`]). It is no background work: it is titled as
//! its own session is, and it outlives its turns, so the relay reports
//! the state its session is in rather than how a run ended. It waits for a
//! person, so its approvals and questions are put to the host under it
//! ([`super::child_inputs`]). Once its relay stopped, as when the daemon
//! unloaded it, a call that names it again, as one that prompts it, links
//! it and is followed again from the saved entry the host saw last, so
//! the host sees the turn the call started whole ([`RelayPhase`]).
//!
//! The registry also records which children each parent announced on this
//! connection: the methods a host may not send for a child are refused for
//! them, and a subagent's question is put to the host under the child
//! ([`AcpClientPort::child_session`]). Closing or resuming the parent
//! forgets its children and stops their relays; a resume announces them
//! again and follows each one that still runs ([`Subagents::resume`]).
//!
//! [`AcpClientPort::child_session`]: crate::AcpClientPort::child_session

use std::{
    collections::HashMap,
    sync::{atomic::AtomicU64, Arc, Mutex, MutexGuard, PoisonError},
};

use agent_client_protocol::v2::schema as v2;
use agent_client_protocol::{v2::ConnectionTo as V2ConnectionTo, Client, Error as AcpError};
use rho_protocol::{
    methods::JobList, BackgroundItem, BackgroundStatus, BackgroundWork, EntryId, JobListParams,
    SessionId, SessionOptions,
};
use tokio::{sync::oneshot, task::JoinHandle};

use super::{
    background::subagent_idle,
    child_inputs::ChildInputs,
    child_jobs::{started_by, StartedChild},
    child_kind::ChildKind,
    port::V2Port,
    relay::{AfterStop, Relay, Show, Stopped},
    requests,
};
use crate::{
    host_features::{HostFeatures, Toggles},
    inputs::{AskGate, Asking},
    updates::Updates,
};
use rho_daemon_link::daemon_client::Daemon;

/// The id a child session has on ACP: its own session's, or its run's
/// when the daemon gave it none.
pub(super) fn child_id(run: &str, session: Option<&SessionId>) -> String {
    session.map_or_else(|| run.to_owned(), |session| session.as_str().to_owned())
}

/// One connection's children, by their ACP id.
pub(super) struct Subagents {
    daemon: Arc<Daemon>,
    /// What the host accepts, which a child's updates are mapped for.
    features: Mutex<HostFeatures>,
    children: Mutex<HashMap<String, Child>>,
    /// Numbers the placeholder cards of calls the host never saw, shared
    /// with the connection's sessions (`sessions::Sessions::placeholders`).
    placeholders: Arc<AtomicU64>,
}

/// A child announced on this connection.
struct Child {
    /// The ACP id of the session that announced it.
    parent: String,
    kind: ChildKind,
    /// The relay of its session's stream, while one runs.
    relay: Option<JoinHandle<()>>,
    state: Arc<Mutex<ChildState>>,
}

/// What the host was told of a child's state, and what would tell it how
/// the child's work ended. Locked while a state is sent, so the child's
/// own copy and the parent's mirror go out together.
#[derive(Default)]
pub(super) struct ChildState {
    pub(super) told: Option<Told>,
    /// How its run ended, as the parent's background list or the daemon's
    /// job list says.
    pub(super) ended: Option<BackgroundStatus>,
    /// Where its relay stands, which a link and the relay's stop both read
    /// under this lock.
    pub(super) phase: RelayPhase,
    /// Whether its parent forgot it, after which the host hears nothing
    /// more of it: an aborted relay may still be handling an event.
    pub(super) released: bool,
    /// The last saved entry of its session that an observe which found it
    /// unloaded replayed, which the host has every event up to, until an
    /// observe that resumes after it is answered. The session's stream
    /// changes as a prompt loads it, so its seq cursor no longer resumes;
    /// this entry does, and the turn the prompt ran since shows.
    pub(super) resume_after: Option<EntryId>,
}

/// Where a child's relay stands. A link and the relay's stop meet here,
/// under the child's state lock: a started session the relay found
/// unloaded replays from its file and ends, so a prompt that loads it
/// meanwhile, whose call links the child, would otherwise go unseen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum RelayPhase {
    /// It observes the child, or is about to.
    #[default]
    Observing,
    /// It observes the child, and a link came since it asked to: it
    /// observes again should its observe end.
    Relinked,
    /// It stopped: no `turn_ended` of its stream is to come.
    Stopped,
}

impl ChildState {
    /// The `idle` a child is due once both its relay stopped and its
    /// parent's list said how its run ended, unless it was told already.
    pub(super) fn settled(&self) -> Option<v2::StateUpdate> {
        match (self.told, self.phase, self.ended) {
            (Some(Told::Idle), _, _) => None,
            (_, RelayPhase::Stopped, Some(status)) => Some(subagent_idle(status)),
            (_, _, _) => None,
        }
    }

    /// Its relay asks to observe it: a link from here on finds the session
    /// as that observe does.
    pub(super) fn observing(&mut self) {
        self.phase = RelayPhase::Observing;
    }

    /// A link to it came: whether its relay, still observing, takes the
    /// link, else it needs a relay anew.
    pub(super) fn relinked(&mut self) -> bool {
        match self.phase {
            RelayPhase::Observing | RelayPhase::Relinked => {
                self.phase = RelayPhase::Relinked;
                true
            }
            RelayPhase::Stopped => false,
        }
    }

    /// Its relay's observe ended as `stopped`: it observes again when its
    /// session's stream ended after a link came, and else stops.
    pub(super) fn relay_stopped(&mut self, stopped: Stopped) -> AfterStop {
        match (stopped, self.phase) {
            (Stopped::Ended, RelayPhase::Relinked) => {
                self.phase = RelayPhase::Observing;
                AfterStop::ObserveAgain
            }
            (Stopped::Ended | Stopped::Lost | Stopped::Released, _) => {
                self.phase = RelayPhase::Stopped;
                AfterStop::Stop
            }
        }
    }
}

impl Child {
    /// Whether its relay still runs, `state` being its state, locked: one
    /// that stopped says so there, under that lock, before its task ends.
    fn relaying(&self, state: &ChildState) -> bool {
        self.relay
            .as_ref()
            .is_some_and(|relay| !relay.is_finished())
            && state.phase != RelayPhase::Stopped
    }
}

impl Drop for Child {
    fn drop(&mut self) {
        if let Some(relay) = self.relay.take() {
            relay.abort();
        }
    }
}

/// Whether a resume replayed its session's history.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Resumed {
    /// `replayFrom: start`: each child replays its own, too.
    Replayed,
    /// No replay: the host hears what is current only.
    Current,
}

/// Whether a child's relay port sends history (see [`V2Port::child`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ChildReplay {
    History,
    Live,
}

impl Subagents {
    pub(super) fn new(daemon: Arc<Daemon>, placeholders: Arc<AtomicU64>) -> Self {
        Self {
            daemon,
            features: Mutex::default(),
            children: Mutex::default(),
            placeholders,
        }
    }

    /// Takes what the host accepts, as `initialize` negotiated it.
    pub(super) fn negotiated(&self, features: HostFeatures) {
        *lock(&self.features) = features;
    }

    /// Records that `parent` announced `child`, a child of `kind`; a child
    /// keeps its first parent and kind.
    pub(super) fn announced(&self, parent: &v2::SessionId, child: &v2::SessionId, kind: ChildKind) {
        lock(&self.children)
            .entry(child.0.to_string())
            .or_insert_with(|| Child {
                parent: parent.0.to_string(),
                kind,
                relay: None,
                state: Arc::default(),
            });
    }

    /// Whether `session` is a child announced on this connection, which
    /// the host may not prompt, configure, resume, close, or delete.
    pub(super) fn is_child(&self, session: &str) -> bool {
        lock(&self.children).contains_key(session)
    }

    /// Whether `parent` announced `child`.
    pub(super) fn is_child_of(&self, parent: &str, child: &str) -> bool {
        lock(&self.children)
            .get(child)
            .is_some_and(|known| known.parent == parent)
    }

    /// Relays each running subagent of `work` that has a session and is not
    /// relayed yet, once `parent` announced it.
    pub(super) fn follow(
        &self,
        cx: &V2ConnectionTo<Client>,
        parent: &v2::SessionId,
        work: &[BackgroundWork],
    ) {
        for (child, session) in sessions(work) {
            self.relay(cx, parent, child, session, Show::Live, Asking::now());
        }
    }

    /// Relays `child`, which `parent` linked, unless it was relayed before.
    /// A child that follows again is relayed anew once its relay stopped;
    /// a relay that still runs takes the link (see [`RelayPhase`]).
    pub(super) fn linked(
        &self,
        cx: &V2ConnectionTo<Client>,
        parent: &v2::SessionId,
        child: String,
        session: SessionId,
    ) {
        let relayed = lock(&self.children).get(&child).is_some_and(|known| {
            match (&known.relay, known.kind.follows_again()) {
                (None, _) => false,
                (Some(_), false) => true,
                (Some(_), true) => {
                    let mut state = lock(&known.state);
                    known.relaying(&state) && state.relinked()
                }
            }
        });
        if !relayed {
            self.relay(cx, parent, child, session, Show::Live, Asking::now());
        }
    }

    /// Announces `child`, a child of `kind`, on `parent`, titled `title`
    /// when known, recording it first.
    pub(super) fn announce(
        &self,
        cx: &V2ConnectionTo<Client>,
        parent: &v2::SessionId,
        child: &v2::SessionId,
        kind: ChildKind,
        title: Option<String>,
    ) {
        self.announced(parent, child, kind);
        let announced = v2::SubagentUpdate::new(child.clone());
        let announced = match title {
            Some(title) => announced.title(title),
            None => announced,
        };
        send(cx, parent, v2::SessionUpdate::SubagentUpdate(announced));
    }

    /// Takes how child `child` of `parent` ended, as the parent's background
    /// list says: the child is told so unless its relay will tell it, or
    /// told it already.
    pub(super) fn ended(
        &self,
        cx: &V2ConnectionTo<Client>,
        parent: &v2::SessionId,
        child: &str,
        status: BackgroundStatus,
    ) {
        let Some(state) = lock(&self.children)
            .get(child)
            .map(|known| Arc::clone(&known.state))
        else {
            return;
        };
        let mut state = lock(&state);
        state.ended = Some(status);
        if let Some(idle) = state.settled() {
            let child = v2::SessionId::new(child);
            tell(cx, parent, &child, &mut state, Told::Idle, idle);
        }
    }

    /// Forgets `parent`'s children and stops their relays, as closing the
    /// parent or resuming it does: after a close the host may no longer
    /// name them, and a resume announces them again.
    pub(super) fn release(&self, parent: &str) {
        let released: Vec<Child> = {
            let mut children = lock(&self.children);
            let ids: Vec<String> = children
                .iter()
                .filter(|(_, child)| child.parent == parent)
                .map(|(id, _)| id.clone())
                .collect();
            ids.iter().filter_map(|id| children.remove(id)).collect()
        };
        for child in &released {
            lock(&child.state).released = true;
        }
        // Each stops its relay as it drops, outside the lock.
        drop(released);
    }

    /// The children of a resume of `parent`, which announced them again
    /// before this: relays each that runs in `work` again, and each session
    /// it started, which it announces again here with its title, from its
    /// start as history when the resume replayed, and otherwise from now.
    /// A replay waits for each child's history and gives every child it
    /// announced its own `replay_complete`, all before the response. The
    /// children's requests wait until the returned gate opens, once the
    /// host has the response.
    pub(super) async fn resume(
        &self,
        cx: &V2ConnectionTo<Client>,
        parent: &v2::SessionId,
        work: &[BackgroundWork],
        resumed: Resumed,
    ) -> AskGate {
        let (gate, asking) = Asking::after();
        let mut relayable: HashMap<String, SessionId> = sessions(work).collect();
        for started in self.started_by(parent).await {
            let id = v2::SessionId::new(started.session.as_str());
            self.announce(cx, parent, &id, ChildKind::Started, started.title);
            relayable.insert(id.0.to_string(), started.session);
        }
        let announced: Vec<String> = lock(&self.children)
            .iter()
            .filter(|(_, child)| child.parent == parent.0.as_ref())
            .map(|(id, _)| id.clone())
            .collect();
        let mut caught_up = Vec::new();
        for child in announced {
            match (relayable.get(&child), resumed) {
                (Some(session), Resumed::Replayed) => {
                    let (told, waited) = oneshot::channel();
                    let history = Show::History {
                        port: V2Port::child(cx.clone(), ChildReplay::History),
                        caught_up: told,
                    };
                    self.relay(cx, parent, child, session.clone(), history, asking.clone());
                    caught_up.push(waited);
                }
                (Some(session), Resumed::Current) => {
                    self.relay(
                        cx,
                        parent,
                        child,
                        session.clone(),
                        Show::Skip,
                        asking.clone(),
                    );
                }
                (None, Resumed::Replayed) => {
                    send(cx, &v2::SessionId::new(child), replay_complete());
                }
                (None, Resumed::Current) => {}
            }
        }
        for waited in caught_up {
            // A relay that stopped first ended its history as it did.
            let _ = waited.await;
        }
        gate
    }

    /// The sessions `parent` started, with their titles, as the daemon's
    /// job list says.
    async fn started_by(&self, parent: &v2::SessionId) -> Vec<StartedChild> {
        match self
            .daemon
            .request::<JobList>(&JobListParams::default())
            .await
        {
            Ok(response) => started_by(&response.jobs, &SessionId::new(parent.0.as_ref())),
            Err(error) => {
                tracing::debug!(target: "rho_coding_agent::app::acp::v2::subagents", %error, "could not list the sessions a session started");
                Vec::new()
            }
        }
    }

    /// Starts relaying `child`'s `session`, showing the replay of its first
    /// observe as `show` says, unless a relay of it still runs: that one
    /// shows the child live, so a history asked of it is over at once. A
    /// relay that takes over from one that stopped shows no live replay
    /// again, only what follows the saved entry the host saw last, if it
    /// saw one ([`ChildState::resume_after`]).
    fn relay(
        &self,
        cx: &V2ConnectionTo<Client>,
        parent: &v2::SessionId,
        child: String,
        session: SessionId,
        show: Show,
        asking: Asking,
    ) {
        let mut children = lock(&self.children);
        let Some(known) = children.get_mut(&child) else {
            return;
        };
        let child = v2::SessionId::new(child);
        let show = match &known.relay {
            Some(_) if known.relaying(&lock(&known.state)) => {
                show.over(cx, &child);
                return;
            }
            // One that stopped, as when it lost the daemon, showed what the
            // child did until then.
            Some(_) => match show {
                Show::Live => Show::Skip,
                show @ (Show::Skip | Show::FromTask { .. } | Show::History { .. }) => show,
            },
            None => show,
        };
        let state = Arc::clone(&known.state);
        lock(&state).observing();
        let features = *lock(&self.features);
        let port = Arc::new(V2Port::child(cx.clone(), ChildReplay::Live));
        let inputs = known.kind.asks_host().then(|| {
            ChildInputs::new(
                Arc::clone(&self.daemon),
                session.clone(),
                &child,
                Arc::clone(&port),
                features,
                Arc::clone(&self.placeholders),
                asking,
            )
        });
        let relay = Relay {
            daemon: Arc::clone(&self.daemon),
            kind: known.kind,
            state,
            port,
            show,
            parent: parent.clone(),
            child,
            session,
            updates: Updates::new(features),
            position: None,
            entry: None,
            pending: None,
            inputs,
        };
        known.relay = Some(tokio::spawn(relay.run()));
    }
}

/// The running subagents of `work` that have a session, by ACP id.
fn sessions(work: &[BackgroundWork]) -> impl Iterator<Item = (String, SessionId)> + '_ {
    work.iter()
        .filter(|work| work.status.is_running())
        .filter_map(|work| match &work.item {
            BackgroundItem::Subagent {
                run,
                session: Some(session),
            } => Some((child_id(run, Some(session)), session.clone())),
            _ => None,
        })
}

/// A child's state, as its own `state_update` and the parent's mirror tell
/// it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Told {
    Running,
    RequiresAction,
    Idle,
    Unknown,
}

/// Tells the host child `child` of `parent` is in state `update`, which is
/// `told`, on the child and then as the parent's mirror, unless that is
/// what it was told last.
pub(super) fn tell(
    cx: &V2ConnectionTo<Client>,
    parent: &v2::SessionId,
    child: &v2::SessionId,
    state: &mut ChildState,
    told: Told,
    update: v2::StateUpdate,
) {
    if state.released || state.told == Some(told) {
        return;
    }
    state.told = Some(told);
    send(cx, child, v2::SessionUpdate::StateUpdate(update.clone()));
    let mirror = v2::SubagentUpdate::new(child.clone()).state(update);
    send(cx, parent, v2::SessionUpdate::SubagentUpdate(mirror));
}

/// A child's `config_option_update`: its options as any session's, each
/// `select` offering only its current value, as the host may not change
/// them.
pub(super) fn child_options(options: &SessionOptions) -> Result<v2::SessionUpdate, AcpError> {
    let options = requests::setup(options, Toggles::Select)?
        .config_options
        .into_iter()
        .map(|mut option| {
            if let v2::SessionConfigKind::Select(select) = &mut option.kind {
                let current = select.current_value.clone();
                let choices = match &select.options {
                    v2::SessionConfigSelectOptions::Grouped(groups) => {
                        groups.iter().flat_map(|group| &group.options).collect()
                    }
                    v2::SessionConfigSelectOptions::Ungrouped(choices) => choices.iter().collect(),
                    // A shape a newer schema adds.
                    _ => Vec::new(),
                };
                let kept: Vec<_> = choices
                    .into_iter()
                    .filter(|choice| choice.value == current)
                    .cloned()
                    .collect();
                if kept.is_empty() {
                    tracing::warn!(target: "rho_coding_agent::app::acp::v2::subagents",
                        option = %option.config_id.0,
                        "a subagent's option offers no choice for its current value"
                    );
                } else {
                    select.options = kept.into();
                }
            }
            option
        })
        .collect();
    Ok(v2::SessionUpdate::ConfigOptionUpdate(
        v2::ConfigOptionUpdate::new(options),
    ))
}

pub(super) fn replay_complete() -> v2::SessionUpdate {
    v2::SessionUpdate::ReplayComplete(v2::ReplayComplete::new())
}

/// Sends `update` on `session`; a host that is gone hears nothing more.
/// Nothing a relay sends announces a child, and [`Subagents::announce`]
/// records the child it announces first.
pub(super) fn send(
    cx: &V2ConnectionTo<Client>,
    session: &v2::SessionId,
    update: v2::SessionUpdate,
) {
    let notification = v2::UpdateSessionNotification::new(session.clone(), update);
    if let Err(error) = cx.send_notification(notification) {
        tracing::debug!(target: "rho_coding_agent::app::acp::v2::subagents", %error, "could not send a subagent's update over ACP v2");
    }
}

pub(super) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
#[path = "subagents_tests.rs"]
mod tests;
