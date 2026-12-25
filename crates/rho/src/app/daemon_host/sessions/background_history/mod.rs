//! Each session's ended background work, which the daemon keeps across the
//! session's unloads and its own restarts and lists with
//! [`wire::SESSION_BACKGROUND_ENDED`], so a client that was away while work
//! started and ended still learns how it ended.
//!
//! A loaded session's background watcher (see `background`) gives the
//! session's record all its tools keep of their work each time it may have
//! changed: the record notes what started and what ended, and is written to
//! `<daemon state dir>/background/<session id>.json` (see [`SessionFiles`])
//! on each change. The tools keep work whose result was delivered, too, so
//! a poll that takes a process's exit before the watcher looks still leaves
//! its end to record.
//!
//! Work runs only while its session is loaded, so a run the daemon saw
//! start and never saw end, because the session's load went, its tools
//! dropped it, or the daemon stopped or died, ended out of sight
//! ([`wire::BackgroundStatus::Lost`]).
//!
//! Every live load of a session shares one record, so a load torn down
//! late never writes over a newer one's, and each owns the runs it saw
//! start, so neither marks the other's lost.
//!
//! The record also says which processes and subagents the session's agent
//! has yet to be told of. What a daemon leaves untold as it stops, restarts or
//! dies, the next one tells the agent ([`BackgroundHistory::lost`]). A result
//! nothing delivered before an idle session's unload waits there too, for the
//! session's next turn ([`LoadHistory::keep_unheard`]). What else goes while
//! the daemon runs on is told to nobody.
//!
//! And it notes, before a daemon wakes the session for a lost task, that it
//! does ([`BackgroundHistory::try_wake`]). An orderly stop or a person's
//! prompt takes that back; an agent's does not, as two agents could keep each
//! other at it with no person there. A daemon that finds it there came after
//! one that crashed since, maybe for what the woken session did, and does not
//! wake it again: it would crash and start over without end.

mod record;

use std::{
    collections::HashMap,
    io,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex, MutexGuard, PoisonError, Weak,
    },
};

use rho_protocol as wire;
use rho_sdk::SessionId;

pub(crate) use self::record::Sighting;
use self::record::{DaemonPhase, InFlight, LoadId, Record};
use crate::{
    app::{
        lost_subagents::{LostSubagent, SavedRun},
        lost_work::{LostInbox, LostWork},
        session_files::SessionFiles,
    },
    config_writer::WriteDurability,
    session::Session as StoredSession,
    subagent,
};

/// The format of a record file. A change to [`Record`]'s shape that an
/// older rho would misread bumps it.
const RECORD_VERSION: u32 = 1;

/// Every session's record of its ended background work. Cheap to clone;
/// clones share it.
#[derive(Clone)]
pub(super) struct BackgroundHistory(Arc<Shared>);

struct Shared {
    /// Where subagents' runs are kept.
    rho_home: PathBuf,
    /// `None` when the directory could not be made: records then live only
    /// as long as their session is loaded.
    files: Option<SessionFiles>,
    /// The record the live loads of each session share (see the module
    /// docs).
    loads: Mutex<HashMap<SessionId, Weak<SessionHistory>>>,
    /// What an earlier daemon left each session that opened since this one
    /// started; none for a session without any, so that what this daemon's
    /// own loads record is never taken for it.
    lost: Mutex<HashMap<SessionId, Lost>>,
    /// The daemon began to stop or restart.
    ending: Arc<AtomicBool>,
}

/// What an earlier daemon left one session.
struct Lost {
    inbox: LostInbox,
    wake: Wake,
}

/// Whether a session was woken for what it lost (see the module docs).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Wake {
    NotYet,
    /// By this daemon, which noted it on disk.
    Tried,
    /// By a daemon that crashed since.
    Crashed,
}

/// One session's record, shared by its live loads.
struct SessionHistory {
    session: SessionId,
    state: Mutex<State>,
    /// The id the next load to share the record takes.
    next_load: AtomicU64,
    ending: Arc<AtomicBool>,
}

/// A session's record, and where it is written.
struct State {
    record: Record,
    /// `None` without a directory, and once the session is deleted, so a
    /// load torn down after does not write its file back.
    files: Option<SessionFiles>,
}

/// A load's hold on its session's record, kept while the session is
/// loaded. Dropping it, as the session leaves, marks the runs the load saw
/// running and never saw end ended out of sight.
pub(super) struct LoadHistory {
    shared: Arc<Shared>,
    history: Arc<SessionHistory>,
    load: LoadId,
}

impl BackgroundHistory {
    /// The records in the state dir of the daemon of `rho_home`. A directory
    /// that cannot be made is logged, and the records are kept in memory
    /// only.
    pub(super) fn open(rho_home: &Path) -> Self {
        let dir = rho_home.join("daemon/background");
        let files = SessionFiles::open(dir, RECORD_VERSION, "ended background work records")
            .inspect_err(|error| {
                let home = rho_home.display();
                tracing::warn!(%home, %error, "could not open the ended background work records");
            })
            .ok();
        Self(Arc::new(Shared {
            rho_home: rho_home.to_path_buf(),
            files,
            loads: Mutex::default(),
            lost: Mutex::default(),
            ending: Arc::default(),
        }))
    }

    /// The daemon begins to stop or restart: what it ends from now on, a
    /// later daemon tells the sessions' agents.
    pub(super) fn begin_stop(&self) {
        // Held to the end, so no wake is noted after.
        let mut lost = self.0.lost();
        self.0.ending.store(true, Ordering::Relaxed);
        for (session, lost) in lost.iter_mut() {
            if lost.wake != Wake::NotYet {
                self.0.take_wake_back(session, lost);
            }
        }
    }

    /// Notes on disk that this daemon wakes `session` for a lost task, before
    /// it does. `false` when it must not: a daemon that did crashed since,
    /// with neither an orderly stop nor a person's prompt between, no lost
    /// task waits any more, this daemon is ending, or the note could not be
    /// kept. Blocks on the disk.
    pub(super) fn try_wake(&self, session: &SessionId) -> bool {
        let mut lost = self.0.lost();
        if self.0.ending.load(Ordering::Relaxed) {
            return false;
        }
        let lost = self.0.lost_of(&mut lost, session);
        // A turn took it, or the session was deleted.
        if !lost.inbox.has_waking() {
            return false;
        }
        match lost.wake {
            Wake::Crashed => false,
            Wake::Tried => true,
            Wake::NotYet => {
                // Flushed: the task may take the whole machine down.
                let noted = self.0.update(session, WriteDurability::Durable, |record| {
                    record.set_woken(/*woken*/ true)
                });
                match noted {
                    Ok(()) => lost.wake = Wake::Tried,
                    Err(error) => {
                        tracing::warn!(%session, %error, "could not note a wake for a lost background task, so not waking the session");
                        self.0.take_wake_back(session, lost);
                    }
                }
                lost.wake == Wake::Tried
            }
        }
    }

    /// A person prompted `session`: a wake after the next crash is not the
    /// same one again.
    pub(super) fn prompted(&self, session: &SessionId) {
        self.take_wake_back_if(session, |wake| wake != Wake::NotYet);
    }

    /// The wake this daemon noted for `session` came to nothing, though the
    /// daemon runs on.
    pub(super) fn wake_failed(&self, session: &SessionId) {
        self.take_wake_back_if(session, |wake| wake == Wake::Tried);
    }

    fn take_wake_back_if(&self, session: &SessionId, noted: impl FnOnce(Wake) -> bool) {
        let mut lost = self.0.lost();
        if let Some(lost) = lost.get_mut(session).filter(|lost| noted(lost.wake)) {
            self.0.take_wake_back(session, lost);
        }
    }

    /// Finds the sessions a daemon that crashed had woken, so that an orderly
    /// stop takes that back for those that did not open since, too. Reads
    /// every session's file.
    pub(super) fn find_woken(&self) {
        let Some(files) = &self.0.files else {
            return;
        };
        let records = files.load_all::<Record>().into_iter();
        let woken = records.filter(|(_, record)| record.woken());
        let woken = woken.map(|(session, _)| session).collect::<Vec<_>>();
        let mut lost = self.0.lost();
        for session in &woken {
            self.0.lost_of(&mut lost, session);
        }
    }

    /// The work an earlier daemon's end took from `session`, or an idle
    /// unload left unheard, that its agent has yet to be told of; the same
    /// ones for every load.
    pub(super) fn lost(&self, session: &SessionId) -> LostInbox {
        let mut lost = self.0.lost();
        self.0.lost_of(&mut lost, session).inbox.clone()
    }

    /// Reads what the runs of `session`'s lost subagents last wrote of
    /// themselves, for the turn that tells of them. Blocks on the disk.
    pub(super) fn read_lost_runs(&self, session: &SessionId) {
        // The files are read with no lock held.
        let inbox = self.lost(session);
        let mut subagents = inbox.subagents();
        self.0.read_runs(&mut subagents);
        inbox.set_read(subagents);
    }

    /// The sessions an earlier daemon's end took a task or a subagent from
    /// that no turn took yet. Reads every session's file.
    pub(super) fn sessions_with_lost_tasks(&self) -> Vec<SessionId> {
        let Some(files) = &self.0.files else {
            return Vec::new();
        };
        let with_tasks = files
            .load_all::<Record>()
            .into_iter()
            .filter(|(_, record)| record.untold().iter().any(LostWork::wakes))
            .map(|(session, _)| session);
        // The file of one opened since may hold tasks of this daemon's own.
        let opened = self.0.lost();
        with_tasks
            .filter(|session| {
                opened
                    .get(session)
                    .is_none_or(|lost| lost.inbox.has_waking())
            })
            .collect()
    }

    /// A new load's hold on `session`'s record: the one another live load
    /// shares, or the one in its file.
    pub(super) fn load(&self, session: &SessionId) -> LoadHistory {
        let mut loads = self.0.loads();
        loads.retain(|_, history| history.strong_count() > 0);
        let history = match loads.get(session).and_then(Weak::upgrade) {
            Some(history) => history,
            None => {
                let (record, lost) = self.0.read(session).reopened();
                let state = State {
                    record,
                    files: self.0.files.clone(),
                };
                if lost {
                    state.save(session);
                }
                let history = Arc::new(SessionHistory {
                    session: session.clone(),
                    state: Mutex::new(state),
                    next_load: AtomicU64::new(0),
                    ending: Arc::clone(&self.0.ending),
                });
                loads.insert(session.clone(), Arc::downgrade(&history));
                history
            }
        };
        let load = LoadId(history.next_load.fetch_add(1, Ordering::Relaxed));
        LoadHistory {
            shared: Arc::clone(&self.0),
            history,
            load,
        }
    }

    /// `rho/session/background/ended` for `session`.
    pub(super) fn ended(&self, session: &SessionId) -> wire::SessionBackgroundEndedResponse {
        let loaded = self.0.loads().get(session).and_then(Weak::upgrade);
        match loaded {
            Some(history) => history.state().record.listing(InFlight::Running),
            None => self.0.read(session).listing(InFlight::Lost),
        }
    }

    /// Forgets deleted `session`'s record, and deletes its file.
    pub(super) fn forget(&self, session: &SessionId) {
        self.0.lost().remove(session);
        if let Some(history) = self
            .0
            .loads()
            .remove(session)
            .and_then(|load| load.upgrade())
        {
            history.state().files = None;
        }
        let Some(files) = &self.0.files else {
            return;
        };
        if let Err(error) = files.forget(session) {
            tracing::warn!(%session, %error, "could not delete the session's ended background work");
        }
    }
}

impl Shared {
    /// What an earlier daemon left `session`, read from its file the first
    /// time, before any load of this daemon's writes there.
    fn lost_of<'a>(
        self: &Arc<Self>,
        lost: &'a mut HashMap<SessionId, Lost>,
        session: &SessionId,
    ) -> &'a mut Lost {
        lost.entry(session.clone()).or_insert_with(|| {
            let record = self.read(session);
            let history = Arc::downgrade(self);
            let told_to = session.clone();
            let inbox = LostInbox::new(record.untold(), move |told| {
                if let Some(history) = history.upgrade() {
                    history.update_logged(&told_to, |record| record.tell(told));
                }
            });
            let wake = match record.woken() {
                true => Wake::Crashed,
                false => Wake::NotYet,
            };
            Lost { inbox, wake }
        })
    }

    /// Fills in what the run of each of `subagents` last wrote of itself, and
    /// drops its session if nothing was saved there: a run cut off before its
    /// first step has only the id.
    fn read_runs(&self, subagents: &mut [LostSubagent]) {
        for subagent in subagents.iter_mut() {
            let run = &subagent.run;
            match subagent::resolve_run_directory_in(&self.rho_home, run) {
                Ok(directory) => {
                    let file = directory.join(subagent::RESULT_FILE_NAME);
                    if let Some(status) = subagent::read_status(&file) {
                        subagent.set_saved(SavedRun { status, file });
                    }
                }
                Err(error) => {
                    tracing::warn!(%run, %error, "could not find a lost subagent's run");
                }
            }
        }
        let sessions = subagents.iter_mut().map(|subagent| &mut subagent.session);
        let sessions: Vec<_> = sessions.filter(|session| session.is_some()).collect();
        let ids: Vec<_> = sessions
            .iter()
            .filter_map(|session| Some(session.as_ref()?.to_string()))
            .collect();
        // Together, as looking for one that isn't there reads every session.
        let saved = StoredSession::workspaces_of(&self.rho_home, &ids);
        for (session, saved) in sessions.into_iter().zip(saved) {
            match saved {
                Ok(Some(_)) => {}
                Ok(None) => *session = None,
                Err(error) => {
                    tracing::warn!(%error, "could not look for a lost subagent's session");
                }
            }
        }
    }

    fn take_wake_back(&self, session: &SessionId, lost: &mut Lost) {
        lost.wake = Wake::NotYet;
        self.update_logged(session, |record| record.set_woken(/*woken*/ false));
    }

    /// [`Self::update`], not flushed, with a failed write only logged.
    fn update_logged(&self, session: &SessionId, change: impl FnOnce(&mut Record) -> bool) {
        if let Err(error) = self.update(session, WriteDurability::Replaceable, change) {
            tracing::warn!(%session, %error, "could not save the session's ended background work");
        }
    }

    /// Changes `session`'s record, loaded or not, and writes it if `change`
    /// says that it did.
    fn update(
        &self,
        session: &SessionId,
        durability: WriteDurability,
        change: impl FnOnce(&mut Record) -> bool,
    ) -> io::Result<()> {
        // Held to the end, so no load reads the file meanwhile.
        let loads = self.loads();
        if let Some(history) = loads.get(session).and_then(Weak::upgrade) {
            let mut state = history.state();
            return match change(&mut state.record) {
                true => state.write(session, durability),
                false => Ok(()),
            };
        }
        let mut record = self.read(session);
        if !change(&mut record) {
            return Ok(());
        }
        let files = self.files.clone();
        State { record, files }.write(session, durability)
    }

    /// Taken before `loads`, never after.
    fn lost(&self) -> MutexGuard<'_, HashMap<SessionId, Lost>> {
        self.lost.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn read(&self, session: &SessionId) -> Record {
        self.files
            .as_ref()
            .and_then(|files| files.load(session))
            .unwrap_or_default()
    }

    fn loads(&self) -> MutexGuard<'_, HashMap<SessionId, Weak<SessionHistory>>> {
        self.loads.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl LoadHistory {
    /// Takes in `sightings`, all the load's tools keep of their work now,
    /// and writes the record when that changed it.
    pub(super) fn observe(&self, sightings: &[Sighting]) {
        let mut state = self.history.state();
        let now = super::super::jobs::unix_now();
        if state.record.observe(self.load, sightings, now) {
            state.save(&self.history.session);
        }
    }

    /// Whether a client asked that the session's results wait for its next
    /// turn, which a later daemon keeps to for what this one leaves untold.
    pub(super) fn set_held(&self, held: bool) {
        let mut state = self.history.state();
        if state.record.set_held(held) {
            state.save(&self.history.session);
        }
    }

    /// The load is about to go while the daemon runs on, with the ends of
    /// `unheard` not given to the agent: its next turn takes them.
    pub(super) fn keep_unheard(&self, unheard: &[wire::BackgroundItem]) {
        let session = &self.history.session;
        // Before the record has them: a first read of its file would take
        // them too.
        let inbox = {
            let mut lost = self.shared.lost();
            self.shared.lost_of(&mut lost, session).inbox.clone()
        };
        let kept = {
            let mut state = self.history.state();
            let kept = state.record.keep_unheard(self.load, unheard);
            if !kept.is_empty() {
                state.save(session);
            }
            kept
        };
        inbox.add(kept);
    }
}

impl Drop for LoadHistory {
    fn drop(&mut self) {
        let mut state = self.history.state();
        if state.record.unload(self.load, self.history.phase()) {
            state.save(&self.history.session);
        }
    }
}

impl SessionHistory {
    fn phase(&self) -> DaemonPhase {
        match self.ending.load(Ordering::Relaxed) {
            true => DaemonPhase::Ending,
            false => DaemonPhase::Running,
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl State {
    /// Writes the record to `session`'s file, unless it has none. Not
    /// flushed: it survives the daemon's restarts and crashes, and a crash
    /// of the machine costs only the latest ends. A failed write is logged;
    /// the next change writes the record whole again.
    fn save(&self, session: &SessionId) {
        if let Err(error) = self.write(session, WriteDurability::Replaceable) {
            tracing::warn!(%session, %error, "could not save the session's ended background work");
        }
    }

    fn write(&self, session: &SessionId, durability: WriteDurability) -> io::Result<()> {
        match &self.files {
            Some(files) => files.save(session, &self.record, durability),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
#[path = "wake_tests.rs"]
mod tests;
