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
//! The record also says which processes the session's agent has yet to be
//! told of. What a daemon leaves untold as it stops, restarts or dies, the
//! next one tells the agent ([`BackgroundHistory::lost`]). What goes while
//! the daemon runs on, as a result nothing would deliver with an idle
//! session's unload, is told to nobody.

mod record;

use std::{
    collections::HashMap,
    path::Path,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex, MutexGuard, PoisonError, Weak,
    },
};

use rho_protocol as wire;
use rho_sdk::SessionId;

pub(crate) use self::record::Sighting;
use self::record::{DaemonPhase, InFlight, LoadId, Record, StoppedBy};
use crate::{
    app::{
        lost_processes::{LostInbox, LostProcess},
        session_files::SessionFiles,
    },
    config_writer::WriteDurability,
};

/// The format of a record file. A change to [`Record`]'s shape that an
/// older rho would misread bumps it.
const RECORD_VERSION: u32 = 1;

/// Every session's record of its ended background work. Cheap to clone;
/// clones share it.
#[derive(Clone)]
pub(super) struct BackgroundHistory(Arc<Shared>);

struct Shared {
    /// `None` when the directory could not be made: records then live only
    /// as long as their session is loaded.
    files: Option<SessionFiles>,
    /// The record the live loads of each session share (see the module
    /// docs).
    loads: Mutex<HashMap<SessionId, Weak<SessionHistory>>>,
    /// What an earlier daemon left each session that opened since this one
    /// started; none for a session without any, so that what this daemon's
    /// own loads record is never taken for it.
    lost: Mutex<HashMap<SessionId, LostInbox>>,
    /// The daemon began to stop or restart.
    ending: Arc<AtomicBool>,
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
    history: Arc<SessionHistory>,
    load: LoadId,
    /// The ending daemon tears the load down: it stops the processes that
    /// end from now on.
    torn_down: AtomicBool,
}

impl BackgroundHistory {
    /// The records in the daemon's `state_dir`. A directory that cannot be
    /// made is logged, and the records are kept in memory only.
    pub(super) fn open(state_dir: &Path) -> Self {
        let dir = state_dir.join("background");
        let files = SessionFiles::open(dir, RECORD_VERSION, "ended background work records")
            .inspect_err(|error| {
                let dir = state_dir.display();
                tracing::warn!(%dir, %error, "could not open the ended background work records");
            })
            .ok();
        Self(Arc::new(Shared {
            files,
            loads: Mutex::default(),
            lost: Mutex::default(),
            ending: Arc::default(),
        }))
    }

    /// The daemon begins to stop or restart: what it ends from now on, a
    /// later daemon tells the sessions' agents.
    pub(super) fn begin_stop(&self) {
        self.0.ending.store(true, Ordering::Relaxed);
    }

    /// The processes an earlier daemon's end took from `session` that its
    /// agent has yet to be told of; the same ones for every load.
    pub(super) fn lost(&self, session: &SessionId) -> LostInbox {
        let mut lost = self.0.lost();
        let inbox = lost.entry(session.clone()).or_insert_with(|| {
            let history = Arc::downgrade(&self.0);
            let told_to = session.clone();
            LostInbox::new(self.0.read(session).untold(), move |told| {
                if let Some(history) = history.upgrade() {
                    history.told(&told_to, told);
                }
            })
        });
        inbox.clone()
    }

    /// The sessions an earlier daemon's end took a task from that no turn
    /// took yet. Reads every session's file.
    pub(super) fn sessions_with_lost_tasks(&self) -> Vec<SessionId> {
        let Some(files) = &self.0.files else {
            return Vec::new();
        };
        let with_tasks = files
            .load_all::<Record>()
            .into_iter()
            .filter(|(_, record)| record.untold().iter().any(LostProcess::wakes))
            .map(|(session, _)| session);
        // The file of one opened since may hold tasks of this daemon's own.
        let opened = self.0.lost();
        with_tasks
            .filter(|session| opened.get(session).is_none_or(LostInbox::has_task))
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
            history,
            load,
            torn_down: AtomicBool::new(false),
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
    /// `session`'s agent was told of `processes`.
    fn told(&self, session: &SessionId, processes: &[LostProcess]) {
        // Held to the end, so no load reads the file meanwhile.
        let loads = self.loads();
        match loads.get(session).and_then(Weak::upgrade) {
            Some(history) => {
                let mut state = history.state();
                if state.record.tell(processes) {
                    state.save(session);
                }
            }
            None => {
                let mut record = self.read(session);
                if record.tell(processes) {
                    let files = self.files.clone();
                    State { record, files }.save(session);
                }
            }
        }
    }

    fn lost(&self) -> MutexGuard<'_, HashMap<SessionId, LostInbox>> {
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
        let stops = match self.torn_down.load(Ordering::Relaxed) {
            true => StoppedBy::Daemon,
            false => StoppedBy::Request,
        };
        if state.record.observe(self.load, sightings, now, stops) {
            state.save(&self.history.session);
        }
    }

    /// The ending daemon tears the load down next.
    pub(super) fn teardown_begins(&self) {
        self.torn_down.store(true, Ordering::Relaxed);
    }

    /// Whether a client asked that the session's results wait for its next
    /// turn, which a later daemon keeps to for what this one leaves untold.
    pub(super) fn set_held(&self, held: bool) {
        let mut state = self.history.state();
        if state.record.set_held(held) {
            state.save(&self.history.session);
        }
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
        let Some(files) = &self.files else {
            return;
        };
        if let Err(error) = files.save(session, &self.record, WriteDurability::Replaceable) {
            tracing::warn!(%session, %error, "could not save the session's ended background work");
        }
    }
}
