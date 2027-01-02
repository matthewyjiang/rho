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
//! dies, the next one tells the agent ([`BackgroundHistory::lost`]). An end
//! still untold as an idle session is unloaded waits there too, for the
//! session's next turn ([`LoadHistory::keep_untold`]). What else goes while
//! the daemon runs on is told to nobody.
//!
//! A clean restart hands off only its own untold runs. The next daemon
//! claims that permission once, before opening any sessions. The records
//! themselves survive until the conversation saves the results.

mod record;

use std::{
    collections::HashMap,
    fs, io,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex, MutexGuard, PoisonError, TryLockError, Weak,
    },
};

use rho_protocol as wire;
use rho_sdk::SessionId;

pub(crate) use self::record::Sighting;
use self::record::{DaemonPhase, InFlight, LoadId, Record};
use rho_atomic_file::{write_bytes_atomically_with_durability, WriteDurability};
use rho_daemon_records::SessionFiles;
use rho_other_agents::subagent;
use rho_sessions::{
    app::{
        lost_subagents::{LostSubagent, SavedRun},
        lost_work::LostInbox,
    },
    session::Session as StoredSession,
    subagent_storage,
};

/// The format of a record file. A change to [`Record`]'s shape that an
/// older rho would misread bumps it.
const RECORD_VERSION: u32 = 1;

/// Every session's record of its ended background work. Cheap to clone;
/// clones share it.
#[derive(Clone)]
pub(super) struct BackgroundHistory(Arc<Shared>);

struct Shared {
    #[cfg(unix)]
    processes: std::sync::OnceLock<rho_sessions::tools::process::helper::Inventory>,
    /// Where subagents' runs are kept.
    rho_home: PathBuf,
    /// `None` when the directory could not be made: records then live only
    /// as long as their session is loaded.
    files: Option<SessionFiles>,
    /// Serialize file access before a session has a shared record, without
    /// holding the registry that restart needs to find the other sessions.
    unloaded: Mutex<()>,
    /// The record the live loads of each session share (see the module
    /// docs).
    loads: Mutex<HashMap<SessionId, Weak<SessionHistory>>>,
    /// What an earlier daemon left each session that opened since this one
    /// started; none for a session without any, so that what this daemon's
    /// own loads record is never taken for it.
    lost: Mutex<HashMap<SessionId, LostInbox>>,
    handoff: Handoff,
    /// The daemon began to stop or restart.
    ending: Arc<AtomicBool>,
}

type Handoff = HashMap<SessionId, Vec<record::WorkId>>;
const HANDOFF: &str = "background-restart.json";

fn claim_handoff(home: &Path) -> io::Result<Handoff> {
    let path = rho_other_agents::paths::daemon_state_dir(home).join(HANDOFF);
    // The daemon owns its state directory exclusively. Never use the
    // permission unless we also took it away from subsequent starts.
    let claimed = path.with_extension("claimed");
    match fs::rename(&path, &claimed) {
        Ok(()) => {
            let bytes = fs::read(&claimed);
            fs::remove_file(claimed)?;
            Ok(serde_json::from_slice(&bytes?)?)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Handoff::new()),
        Err(error) => Err(error),
    }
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
    #[cfg(unix)]
    pub(super) fn processes(
        &self,
    ) -> &std::sync::OnceLock<rho_sessions::tools::process::helper::Inventory> {
        &self.0.processes
    }

    /// The records in the state dir of the daemon of `rho_home`. A directory
    /// that cannot be made is logged, and the records are kept in memory
    /// only.
    pub(super) fn open(rho_home: &Path) -> Self {
        let dir = rho_other_agents::paths::daemon_state_dir(rho_home).join("background");
        let files = SessionFiles::open(dir, RECORD_VERSION, "ended background work records")
            .inspect_err(|error| {
                let home = rho_home.display();
                tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::background_history", %home, %error, "could not open the ended background work records");
            })
            .ok();
        Self(Arc::new(Shared {
            #[cfg(unix)]
            processes: Default::default(),
            rho_home: rho_home.to_path_buf(),
            files,
            unloaded: Mutex::default(),
            loads: Mutex::default(),
            lost: Mutex::default(),
            handoff: claim_handoff(rho_home).unwrap_or_else(|error| {
                tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::background_history", %error, "could not claim background work after restart");
                Handoff::new()
            }),
            ending: Arc::default(),
        }))
    }

    /// The daemon begins to stop or restart: what it ends from now on, a
    /// later daemon tells the sessions' agents.
    pub(super) fn begin_stop(&self) {
        self.0.ending.store(true, Ordering::Relaxed);
    }

    pub(super) async fn hand_off(&self) {
        // Leave half the stop's handoff budget for the atomic write, even if
        // several sessions have saves that never finish.
        let deadline = tokio::time::Instant::now() + super::stop::LAST_WRITES_TIMEOUT / 2;
        let mut handoff = Handoff::new();
        let mut pending: Vec<_> = self.0.loads().values().filter_map(Weak::upgrade).collect();
        loop {
            pending.retain(|load| {
                let state = match load.state.try_lock() {
                    Ok(state) => state,
                    Err(TryLockError::Poisoned(state)) => state.into_inner(),
                    Err(TryLockError::WouldBlock) => return true,
                };
                let work = state.record.handoff();
                if !work.is_empty() {
                    handoff.insert(load.session.clone(), work);
                }
                false
            });
            if pending.is_empty() || tokio::time::Instant::now() >= deadline {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(1)).await;
        }
        for load in pending {
            tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::background_history", session = %load.session, "still saving at restart; background work will wait for the next turn");
        }
        if handoff.is_empty() {
            return;
        }
        let path = rho_other_agents::paths::daemon_state_dir(&self.0.rho_home).join(HANDOFF);
        let _ = tokio::task::spawn_blocking(move || Self::write_handoff(&path, handoff)).await;
    }

    fn write_handoff(path: &Path, handoff: Handoff) {
        let saved = serde_json::to_vec(&handoff)
            .map_err(io::Error::from)
            .and_then(|bytes| {
                // No surer than the records it names, and the stop is short of time.
                let durability = WriteDurability::Replaceable;
                write_bytes_atomically_with_durability(path, &bytes, durability)
            });
        if let Err(error) = saved {
            tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::background_history", %error, "background work will wait for the next turn after restart");
        }
    }

    /// The work an earlier daemon's end took from `session`, or an idle
    /// unload left untold, that its agent has yet to be told of; the same
    /// ones for every load.
    pub(super) fn lost(&self, session: &SessionId) -> LostInbox {
        let mut lost = self.0.lost();
        self.0.lost_of(&mut lost, session).clone()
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

    /// Whether `session` has yet to be told of a task or subagent a clean
    /// restart took, which would wake it.
    pub(super) fn lost_in_restart(&self, session: &SessionId) -> bool {
        self.0.handoff.contains_key(session) && self.lost(session).has_waking()
    }

    /// Whether `session`'s results wait for its next turn.
    pub(super) fn holds(&self, session: &SessionId) -> bool {
        self.0.read(session).held()
    }

    pub(super) fn sessions_with_lost_tasks(&self) -> Vec<SessionId> {
        self.0.handoff.keys().cloned().collect()
    }

    /// A new load's hold on `session`'s record: the one another live load
    /// shares, or the one in its file.
    pub(super) fn load(&self, session: &SessionId) -> LoadHistory {
        let _unloaded = self.0.unloaded();
        let mut loads = self.0.loads();
        loads.retain(|_, history| history.strong_count() > 0);
        let history = match loads.get(session).and_then(Weak::upgrade) {
            Some(history) => history,
            None => {
                drop(loads);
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
                self.0
                    .loads()
                    .insert(session.clone(), Arc::downgrade(&history));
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
        let _unloaded = self.0.unloaded();
        let removed = self.0.loads().remove(session);
        if let Some(history) = removed.and_then(|load| load.upgrade()) {
            history.state().files = None;
        }
        let Some(files) = &self.0.files else {
            return;
        };
        if let Err(error) = files.forget(session) {
            tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::background_history", %session, %error, "could not delete the session's ended background work");
        }
    }
}

impl Shared {
    /// What an earlier daemon left `session`, read from its file the first
    /// time, before any load of this daemon's writes there.
    fn lost_of<'a>(
        self: &Arc<Self>,
        lost: &'a mut HashMap<SessionId, LostInbox>,
        session: &SessionId,
    ) -> &'a mut LostInbox {
        lost.entry(session.clone()).or_insert_with(|| {
            let record = self.read(session);
            let history = Arc::downgrade(self);
            let told_to = session.clone();
            let handoff = self.handoff.get(session).map_or(&[][..], Vec::as_slice);
            LostInbox::new(record.recover(handoff), move |told| {
                if let Some(history) = history.upgrade() {
                    history.update_logged(&told_to, |record| record.tell(told));
                }
            })
        })
    }

    /// Fills in what the run of each of `subagents` last wrote of itself, and
    /// drops its session if nothing was saved there: a run cut off before its
    /// first step has only the id.
    fn read_runs(&self, subagents: &mut [LostSubagent]) {
        for subagent in subagents.iter_mut() {
            let run = &subagent.run;
            match subagent_storage::resolve_run_directory_in(&self.rho_home, run) {
                Ok(directory) => {
                    let file = directory.join(subagent::RESULT_FILE_NAME);
                    if let Some(status) = subagent::read_status(&file) {
                        subagent.set_saved(SavedRun { status, file });
                    }
                }
                Err(error) => {
                    tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::background_history", %run, %error, "could not find a lost subagent's run");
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
                    tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::background_history", %error, "could not look for a lost subagent's session");
                }
            }
        }
    }

    /// [`Self::update`], not flushed, with a failed write only logged.
    fn update_logged(&self, session: &SessionId, change: impl FnOnce(&mut Record) -> bool) {
        if let Err(error) = self.update(session, WriteDurability::Replaceable, change) {
            tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::background_history", %session, %error, "could not save the session's ended background work");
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
        let unloaded = self.unloaded();
        let loaded = self.loads().get(session).and_then(Weak::upgrade);
        if let Some(history) = loaded {
            drop(unloaded);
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
    fn lost(&self) -> MutexGuard<'_, HashMap<SessionId, LostInbox>> {
        self.lost.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn read(&self, session: &SessionId) -> Record {
        self.files
            .as_ref()
            .and_then(|files| files.load(session))
            .unwrap_or_default()
    }

    fn unloaded(&self) -> MutexGuard<'_, ()> {
        self.unloaded.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn loads(&self) -> MutexGuard<'_, HashMap<SessionId, Weak<SessionHistory>>> {
        self.loads.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl LoadHistory {
    /// Takes in `sightings`, all the load's tools keep of their work now,
    /// and writes the record when that changed it.
    pub(super) fn observe(&self, sightings: &[Sighting]) -> bool {
        let mut state = self.history.state();
        let now = super::super::jobs::unix_now();
        if !state.record.observe(self.load, sightings, now) {
            return false;
        }
        let session = &self.history.session;
        if let Err(error) = state.write(session, WriteDurability::Replaceable) {
            tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::background_history", %session, %error, "could not save the session's ended background work");
            return false;
        }
        state.files.is_some()
    }

    #[cfg(unix)]
    pub(super) fn track_process(&self, id: &str) {
        if let Some(inventory) = self.shared.processes.get() {
            inventory.track(&self.history.session, id);
        }
    }

    #[cfg(unix)]
    pub(super) fn retire_processes(&self, receipts: &[String]) {
        let Some(inventory) = self.shared.processes.get() else {
            return;
        };
        for id in receipts {
            if let Err(error) = inventory.retire(&self.shared.rho_home, &self.history.session, id) {
                tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::background_history", %id, %error, "could not retire a delivered process result");
            }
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
    /// its work the agent was not told of: its next turn takes them.
    pub(super) fn keep_untold(&self) {
        let session = &self.history.session;
        // Before the record has them: a first read of its file would take
        // them too.
        let inbox = {
            let mut lost = self.shared.lost();
            self.shared.lost_of(&mut lost, session).clone()
        };
        let kept = {
            let mut state = self.history.state();
            let kept = state.record.keep_untold(self.load);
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
            tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::background_history", %session, %error, "could not save the session's ended background work");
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
pub(super) mod tests;
