//! A session's queue: the messages that wait for a turn of their own
//! ([`rho_protocol::SessionQueue`]), sent while a turn was under way or
//! accepted by a turn that has yet to begin them.
//!
//! Each is saved before its sender hears yes, and leaves once its turn
//! began, so a daemon that ends at any point neither loses nor repeats one
//! (see [`load`]). The queue runs on by itself after a turn that completed
//! and after a restart or an update. After any other end, a new prompt can
//! resume it unless an agent would release a person's message ([`State::resume`]).
//!
//! A message sent for the turn under way joins that turn while it waits, and
//! leaves once the conversation it was read in is saved ([`joins`]).
//!
//! [`next`] starts the messages. [`change`] is every change to a loaded
//! session's queue, which its clients follow.

use std::{
    collections::HashMap,
    convert::Infallible,
    future::Future,
    io,
    path::{Path, PathBuf},
    sync::{atomic::AtomicBool, Arc, Mutex, MutexGuard, PoisonError, Weak},
};

use rho_protocol::{
    ErrorCode, QueueRemoval, RpcError, SessionChange, SessionQueue, SteerId, TurnId,
};
use rho_sdk::SessionId;
use tokio::sync::Notify;

use super::{prompt_keys::KeyDigest, Sessions};
use crate::app::daemon_host::jobs::{JobRegistry, SessionJob};
use rho_daemon_records::RecordWriter;
use rho_sessions::{app::peer_sessions::Expectation, session::SessionPersistence};

mod admission;
mod aside;
mod change;
mod joins;
mod load;
mod message;
mod next;
mod requests;
mod restart;
mod settings;
mod store;

use joins::Joining;
pub(super) use joins::ReadUpTo;
pub(in crate::app::daemon_host) use message::Asker;
pub(super) use message::{Brought, Message, Owner};
pub(super) use requests::busy;
pub(super) use settings::{setting, SettingWaits};
use store::{QueueFile, Saved};

/// Every session's queue, loaded or not.
pub(super) struct Queues {
    dir: PathBuf,
    writer: Option<RecordWriter>,
    sessions: Weak<Sessions>,
    queues: Mutex<HashMap<SessionId, Arc<Queue>>>,
    /// The files that did not read, until their session told of them (see
    /// [`aside`]).
    untold: Mutex<HashMap<SessionId, Vec<PathBuf>>>,
}

impl Queues {
    /// The queues saved in the daemon's `state_dir`, as the last turns in
    /// `jobs` leave them, whose messages `sessions` runs.
    pub(super) fn open(state_dir: &Path, jobs: &JobRegistry, sessions: Weak<Sessions>) -> Self {
        let dir = state_dir.join("queues");
        let writer = RecordWriter::open(dir.clone(), "session-queues")
            .inspect_err(|error| tracing::error!(target: "rho_coding_agent::app::daemon_host::sessions::queue", %error, "could not open the sessions' queues"))
            .ok();
        let found = store::read_all(&dir);
        let queues = found
            .queues
            .into_iter()
            .map(|(id, saved)| {
                let last = match jobs.session_job(&id) {
                    SessionJob::Last(job) => job.turn,
                    SessionJob::Busy(_) | SessionJob::New => None,
                };
                let queue = Queue {
                    file: Some(QueueFile::of(&dir, &writer, &id)),
                    sessions: Weak::clone(&sessions),
                    state: Mutex::new(load::loaded(saved, last.as_ref())),
                    saving: Mutex::default(),
                    moved: Notify::new(),
                    joining: tokio::sync::Mutex::default(),
                    admitting: AtomicBool::default(),
                };
                // Clears the mark to run on, on disk before anything runs.
                queue.mark(/*run_on*/ false);
                (id, Arc::new(queue))
            })
            .collect();
        if let Some(writer) = &writer {
            writer.all_saved();
        }
        Self {
            dir,
            writer,
            sessions,
            queues: Mutex::new(queues),
            untold: Mutex::new(found.untold),
        }
    }

    /// Session `id`'s queue, which only memory holds for a session that is
    /// never saved.
    pub(super) fn of(&self, id: &SessionId, persistence: SessionPersistence) -> Arc<Queue> {
        let mut queues = self.lock();
        let queue = queues.entry(id.clone()).or_insert_with(|| {
            Arc::new(Queue {
                file: match persistence {
                    SessionPersistence::Saved => Some(QueueFile::of(&self.dir, &self.writer, id)),
                    SessionPersistence::Ephemeral => None,
                },
                sessions: Weak::clone(&self.sessions),
                state: Mutex::default(),
                saving: Mutex::default(),
                moved: Notify::new(),
                joining: tokio::sync::Mutex::default(),
                admitting: AtomicBool::default(),
            })
        });
        Arc::clone(queue)
    }

    /// Whether `queue` is still session `id`'s: not once it was deleted.
    fn has(&self, id: &SessionId, queue: &Arc<Queue>) -> bool {
        self.existing(id).is_some_and(|it| Arc::ptr_eq(&it, queue))
    }

    /// Session `id`'s queue, if it had one.
    fn existing(&self, id: &SessionId) -> Option<Arc<Queue>> {
        self.lock().get(id).cloned()
    }

    /// Session `id` is gone, with every message that waited.
    ///
    /// # Errors
    ///
    /// When a file on disk may still hold their text; call it again then.
    pub(super) fn forget(&self, id: &SessionId) -> io::Result<()> {
        self.untold().remove(id);
        let queue = self.lock().remove(id);
        if let Some(queue) = queue {
            queue.edit(|state| state.messages.clear());
        }
        QueueFile::of(&self.dir, &self.writer, id).delete()
    }

    /// What becomes of the message whose turn the last daemon's end cut off
    /// in session `id`, while it waits.
    pub(super) fn cut_off(&self, id: &SessionId) -> Option<CutOff> {
        let queue = self.existing(id)?;
        let state = queue.lock();
        let cut_off = state.cut_off.as_ref()?;
        let waits = state.waiting().any(|message| message.key == *cut_off);
        waits.then_some(match state.hold {
            Some(_) => CutOff::Held,
            None => CutOff::RunsOn,
        })
    }

    /// Whether a message waits in session `id`, or it is yet to tell of a
    /// file that did not read.
    pub(super) fn waits(&self, id: &SessionId) -> bool {
        self.untold().contains_key(id) || self.existing(id).is_some_and(|queue| !queue.is_empty())
    }

    /// The sessions in which messages wait, or that are yet to tell of a
    /// file that did not read.
    pub(super) fn sessions(&self) -> Vec<SessionId> {
        let mut sessions: Vec<_> = self.untold().keys().cloned().collect();
        let queues = self.lock();
        let waiting = queues.iter().filter(|(_, queue)| !queue.is_empty());
        sessions.extend(waiting.map(|(id, _)| id.clone()));
        sessions
    }

    /// The sessions whose queue runs on.
    fn running_on(&self) -> Vec<SessionId> {
        self.lock()
            .iter()
            .filter(|(_, queue)| queue.runs_on())
            .map(|(id, _)| id.clone())
            .collect()
    }

    /// The daemon ends to be restarted or updated: the next one runs on the
    /// queues that are not held.
    pub(super) fn leave_running(&self) {
        let queues: Vec<_> = self.lock().values().cloned().collect();
        for queue in queues.iter().filter(|queue| !queue.is_empty()) {
            queue.mark(/*run_on*/ true);
        }
        if let Some(writer) = &self.writer {
            // Without its mark a queue stays held.
            writer.all_placed();
        }
    }

    /// See [`RecordWriter::limit_waits`].
    pub(super) fn limit_waits(&self, until: std::time::Instant) {
        if let Some(writer) = &self.writer {
            writer.limit_waits(until);
        }
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<SessionId, Arc<Queue>>> {
        // Only ever inserted into or removed from whole.
        self.queues.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn untold(&self) -> MutexGuard<'_, HashMap<SessionId, Vec<PathBuf>>> {
        self.untold.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// One session's queue. Its locks go in this order: `joining`, the session's
/// turn, `saving`, `state`. The last two are leaves but for each other.
pub(super) struct Queue {
    file: Option<QueueFile>,
    sessions: Weak<Sessions>,
    state: Mutex<State>,
    /// Held by a change until the disk has it, so that `state`, which the
    /// daemon's lists read, waits for no disk.
    saving: Mutex<()>,
    /// Told as it changes, and whenever its next message may start.
    moved: Notify,
    /// Held while messages join the turn under way, and while one is taken
    /// back from it, across what the run answers. Before the session is
    /// loaded, held to add it or to save a prompt to it.
    pub(super) joining: tokio::sync::Mutex<()>,
    /// A prompt is being saved, which counts as one that waits: set under
    /// the lock of the loaded sessions.
    admitting: AtomicBool,
}

#[derive(Clone)]
struct QueueHold {
    /// Why the first message could not run.
    problem: Option<String>,
}

#[derive(Clone, Default)]
struct State {
    /// In the order they run.
    messages: Vec<Arc<Message>>,
    /// The one whose turn started and has yet to begin it: it waits in the
    /// file, but no more in the list.
    starting: Option<TurnId>,
    /// Keeps local senders waiting until a turn takes over the debt or
    /// the queue stops trying. Only the live queue owns these, not copies
    /// of a message held by a run or a client.
    unread: HashMap<TurnId, Arc<Expectation>>,
    /// Those the turn under way took, by their turn.
    joins: HashMap<TurnId, Joining>,
    /// The steers the model took while one of those was
    /// [`Joining::Offered`]: that one may be among them.
    taken_early: Vec<SteerId>,
    /// Whether they wait for a person's next message.
    hold: Option<QueueHold>,
    /// The key of the message whose turn the last daemon's end cut off
    /// before it began, that turn being the session's last until the
    /// message runs as another.
    cut_off: Option<KeyDigest>,
    /// The session's settings that wait to apply, in the order chosen.
    settings: Vec<Arc<SessionChange>>,
    /// How many of them, the first, the last daemon left, until the session
    /// loads.
    settings_left: usize,
}

/// What becomes of the message whose turn the last daemon's end cut off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CutOff {
    RunsOn,
    Held,
}

impl State {
    fn can_send_now(&self, message: &Message) -> bool {
        self.hold.is_none()
            && message.owner == Owner::Person
            && matches!(self.joins.get(&message.turn), Some(Joining::Staged(..)))
    }

    /// The messages a list shows.
    fn waiting(&self) -> impl Iterator<Item = &Arc<Message>> {
        self.not_starting()
            .filter(|message| !matches!(self.joins.get(&message.turn), Some(Joining::Shown)))
    }

    fn not_starting(&self) -> impl Iterator<Item = &Arc<Message>> {
        self.messages
            .iter()
            .filter(|message| Some(&message.turn) != self.starting.as_ref())
    }

    fn position(&self, turn: &TurnId) -> Option<usize> {
        self.messages
            .iter()
            .position(|message| message.turn == *turn)
    }

    /// Takes message `turn` out.
    fn take(&mut self, turn: &TurnId) -> bool {
        let position = self.position(turn);
        if let Some(position) = position {
            self.messages.remove(position);
        }
        if self.starting.as_ref() == Some(turn) {
            self.starting = None;
        }
        self.unread.remove(turn);
        self.joins.remove(turn);
        position.is_some()
    }

    /// The message whose turn is next, if one may start now.
    fn next(&self) -> Option<&Arc<Message>> {
        match self.hold.is_some() || self.starting.is_some() {
            true => None,
            false => self.messages.first(),
        }
    }

    /// Holds the messages, for `problem` if there is one: a reason they were
    /// held for before stays until they are released.
    fn hold(&mut self, problem: Option<String>) {
        if problem.is_some() || self.hold.is_none() {
            self.hold = Some(QueueHold { problem });
        }
    }

    /// Only a person can resume a queue holding a person's message. Their
    /// new instruction goes first; agent prompts keep their send order.
    fn resume(&mut self, owner: &Owner, turn: &TurnId) {
        if self.hold.is_none() {
            return;
        }
        match owner {
            Owner::Person => {
                if let Some(at) = self.position(turn) {
                    self.messages[..=at].rotate_right(1);
                }
            }
            Owner::Session(_) | Owner::Agent => {
                if self.messages.iter().any(|held| held.owner == Owner::Person) {
                    return;
                }
            }
            Owner::Machine(_) | Owner::Bot => return,
        }
        self.release();
    }

    fn release(&mut self) {
        self.hold = None;
    }
}

impl Queue {
    /// A queue nothing saves or runs, until its session is added.
    pub(super) fn detached() -> Arc<Self> {
        Arc::new(Self {
            file: None,
            sessions: Weak::new(),
            state: Mutex::default(),
            saving: Mutex::default(),
            moved: Notify::new(),
            joining: tokio::sync::Mutex::default(),
            admitting: AtomicBool::default(),
        })
    }

    /// The queue as clients see it.
    pub(super) fn listed(&self) -> SessionQueue {
        self.listed_with(/*movable*/ false)
    }

    fn listed_with(&self, movable: bool) -> SessionQueue {
        let state = self.lock();
        let messages: Vec<_> = state
            .waiting()
            .map(|message| {
                let mut listed = message.listed();
                listed.can_send_now = movable && state.can_send_now(message);
                listed
            })
            .collect();
        if messages.is_empty() {
            return SessionQueue::default();
        }
        let problem = state.hold.as_ref().and_then(|hold| hold.problem.clone());
        SessionQueue::new(state.hold.is_some(), messages, problem)
    }

    /// Whether message `turn` is here, its turn started or not.
    fn holds(&self, turn: &TurnId) -> bool {
        self.lock().position(turn).is_some()
    }

    #[cfg(test)]
    pub(super) fn holds_any(&self) -> bool {
        !self.is_empty()
    }

    fn is_empty(&self) -> bool {
        self.lock().messages.is_empty()
    }

    /// Every turn that names the message `turn` names, if it waits here.
    pub(super) fn names_of(&self, turn: &TurnId) -> Vec<TurnId> {
        let state = self.lock();
        let Some(at) = state.position(turn) else {
            return Vec::new();
        };
        let mut names = state.messages[at].earlier.clone();
        names.push(turn.clone());
        names
    }

    /// Whether messages wait that the daemon runs by itself.
    pub(super) fn runs_on(&self) -> bool {
        let state = self.lock();
        state.next().is_some() || (state.hold.is_none() && state.waiting().next().is_some())
    }

    /// The message whose turn is next, if one may start now.
    pub(super) fn next(&self) -> Option<Arc<Message>> {
        self.lock().next().cloned()
    }

    /// Resolves once it changes, or a turn, a delete or a setting that went
    /// before its next message is over, from now on.
    pub(super) fn moved(&self) -> impl Future<Output = ()> + '_ {
        self.moved.notified()
    }

    /// The turn of the message named by `key`, if it waits.
    pub(super) fn waits_with(&self, key: &KeyDigest) -> Option<TurnId> {
        self.lock()
            .not_starting()
            .find(|message| message.key == *key)
            .map(|message| message.turn.clone())
    }

    /// Adds `message`, saved before this returns, or not at all.
    #[cfg(test)]
    fn add(&self, message: &Arc<Message>) -> io::Result<()> {
        self.enqueue(message, /*pending*/ None)
    }

    fn enqueue(&self, message: &Arc<Message>, pending: Option<Expectation>) -> io::Result<()> {
        self.try_edit(|state| {
            let before = |other: &Arc<Message>| {
                !message.steers || other.steers || state.starting.as_ref() == Some(&other.turn)
            };
            let at = state
                .messages
                .iter()
                .rposition(before)
                .map_or(0, |at| at + 1);
            state.messages.insert(at, Arc::clone(message));
            state.resume(&message.owner, &message.turn);
            if let Some(pending) = pending {
                state.unread.insert(message.turn.clone(), Arc::new(pending));
            }
        })
    }

    /// Adds `message`, whose turn started and will not begin it yet.
    fn add_starting(&self, message: &Arc<Message>) -> io::Result<()> {
        self.try_edit(|state| {
            state.messages.insert(0, Arc::clone(message));
            state.starting = Some(message.turn.clone());
        })
    }

    /// Message `turn`'s turn started, if it waits here.
    fn starts(&self, message: &Message) {
        self.edit(|state| {
            state.resume(&message.owner, &message.turn);
            if state.position(&message.turn).is_some() {
                state.starting = Some(message.turn.clone());
            }
        });
    }

    /// Message `turn` waits here no more.
    fn left(&self, turn: &TurnId) -> bool {
        self.edit(|state| state.take(turn))
    }

    /// Turn `turn` ended. Its message, when the turn never began it, waits
    /// again as another turn if its client asked to keep it: returns its key
    /// then.
    fn put_back(&self, turn: &TurnId) -> Option<KeyDigest> {
        self.edit(|state| {
            let at = state.position(turn)?;
            if !state.messages[at].kept {
                state.take(turn);
                return None;
            }
            let again = Arc::new(new_turn(&state.messages[at]));
            let key = again.key.clone();
            state.unread.remove(turn);
            state.messages[at] = again;
            state.starting = None;
            Some(key)
        })
    }

    fn hold(&self, problem: Option<String>) {
        self.edit(|state| state.hold(problem));
    }

    /// `message` could not start for `error`. Returns whether it left the
    /// queue for good, which a person's never does, so nothing they wrote is
    /// lost, nor any when only this machine is in trouble: such a one stays
    /// and holds the rest. Changes nothing when the message is no longer
    /// next, as when it was removed or held meanwhile.
    fn refuse(&self, message: &Arc<Message>, error: &RpcError) -> bool {
        let may_pass = matches!(
            error.error_code(),
            Some(ErrorCode::InternalError | ErrorCode::CredentialStoreUnavailable)
        );
        self.edit(|state| {
            if !state.next().is_some_and(|next| Arc::ptr_eq(next, message)) {
                return false;
            }
            if may_pass || message.owner == Owner::Person {
                state.hold(Some(error.message.clone()));
                return false;
            }
            state.take(&message.turn)
        })
    }

    /// Drops the messages `began` says are in the conversation, as a daemon
    /// that ended right after it saved one leaves it.
    pub(super) fn forget_begun(&self, began: impl Fn(&KeyDigest) -> bool) {
        self.edit(|state| {
            state.messages.retain(|message| {
                if began(&message.key) {
                    state.unread.remove(&message.turn);
                    return false;
                }
                true
            });
        });
    }

    /// Message `turn`, if it waits and `asker` reaches it.
    fn read(&self, turn: &TurnId, asker: &Asker) -> Option<Arc<Message>> {
        let state = self.lock();
        let found = state.waiting().find(|message| message.is_named(turn));
        found
            .filter(|message| asker.reaches(&message.owner))
            .cloned()
    }

    /// Takes message `turn` out for `asker`; `None` when it may not. An
    /// earlier name of one that waits again finds it too: "not found" tells
    /// a client that nothing else has the message.
    fn remove(&self, turn: &TurnId, asker: &Asker) -> io::Result<Option<QueueRemoval>> {
        self.try_edit(|state| {
            let named = state.messages.iter().find(|message| message.is_named(turn));
            let Some(message) = named.cloned() else {
                return Some(QueueRemoval::NotFound);
            };
            if !asker.reaches(&message.owner) {
                return None;
            }
            // One that joined is taken back from its turn first
            // ([`joins`]), or that turn has it.
            let joined = state.joins.contains_key(&message.turn);
            if joined || state.starting.as_ref() == Some(&message.turn) {
                return Some(QueueRemoval::Started);
            }
            state.take(&message.turn);
            Some(QueueRemoval::Removed)
        })
    }

    /// Has the file say whether the next daemon runs it on, which it never does
    /// with one that is held. Does not wait for the disk.
    fn mark(&self, run_on: bool) {
        let _saving = self.saving();
        let state = self.lock().clone();
        let Some(file) = self
            .file
            .as_ref()
            .filter(|_| !run_on || state.hold.is_none())
        else {
            return;
        };
        if let Err(error) = file.queue(state.saved(run_on)) {
            tracing::error!(target: "rho_coding_agent::app::daemon_host::sessions::queue", %error, "could not mark a session's queue");
        }
    }

    /// Changes the queue as `edit` does, or leaves it as it was when the
    /// change cannot be saved.
    fn try_edit<T>(&self, edit: impl FnOnce(&mut State) -> T) -> io::Result<T> {
        self.change(edit, Err)
    }

    /// Changes the queue as `edit` does. A file that could not follow is
    /// put right by the next change, or as a later daemon reads it.
    fn edit<T>(&self, edit: impl FnOnce(&mut State) -> T) -> T {
        let logged = |error: io::Error| {
            tracing::error!(target: "rho_coding_agent::app::daemon_host::sessions::queue", %error, "could not save a session's queue");
            Ok::<_, Infallible>(())
        };
        let Ok(edited) = self.change(edit, logged);
        edited
    }

    /// Changes the queue as `edit` does once the disk has it, or `unsaved`
    /// says to go on without.
    fn change<T, E>(
        &self,
        edit: impl FnOnce(&mut State) -> T,
        unsaved: impl FnOnce(io::Error) -> Result<(), E>,
    ) -> Result<T, E> {
        let saving = self.saving();
        let before = self.lock().clone();
        let mut next = before.clone();
        let edited = edit(&mut next);
        next.settle();
        if !next.same_saved(&before) {
            self.save(&next).or_else(unsaved)?;
        }
        let held = next
            .hold
            .as_ref()
            .filter(|_| !next.unread.is_empty())
            .map(|hold| (std::mem::take(&mut next.unread), hold.problem.clone()));
        *self.lock() = next;
        drop(saving);
        if let Some((waiting, problem)) = held {
            for sender in waiting.values() {
                sender.tell_queue_held(problem.clone());
            }
        }
        Ok(edited)
    }

    fn save(&self, state: &State) -> io::Result<()> {
        match &self.file {
            Some(file) => file.write(state.saved(/*run_on*/ false)),
            None => Ok(()),
        }
    }

    fn saving(&self) -> MutexGuard<'_, ()> {
        self.saving.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        // Only ever replaced whole.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl State {
    fn saved(&self, run_on: bool) -> Saved {
        Saved {
            run_on,
            messages: self.messages.clone(),
            settings: self.settings.clone(),
        }
    }

    /// Whether a file of `other` holds what one of this would.
    fn same_saved(&self, other: &Self) -> bool {
        fn same<T>(these: &[Arc<T>], those: &[Arc<T>]) -> bool {
            these.len() == those.len()
                && std::iter::zip(these, those).all(|(a, b)| Arc::ptr_eq(a, b))
        }
        same(&self.messages, &other.messages) && same(&self.settings, &other.settings)
    }

    /// Nothing is held where nothing waits.
    fn settle(&mut self) {
        if self.messages.is_empty() {
            self.starting = None;
            self.unread.clear();
            self.joins.clear();
            self.taken_early.clear();
            self.release();
            self.cut_off = None;
        }
    }
}

/// `message`, to run as another turn than the one that ended before it
/// began, which clients saw end. Whoever sent it heard that end, and is owed
/// the new turn's as after a restart.
fn new_turn(message: &Message) -> Message {
    let mut earlier = message.earlier.clone();
    earlier.push(message.turn.clone());
    Message {
        earlier,
        turn: TurnId::new(uuid::Uuid::new_v4().hyphenated().to_string()),
        claim: None,
        ..message.clone()
    }
}

#[cfg(test)]
#[path = "queue_tests.rs"]
pub(super) mod tests;
