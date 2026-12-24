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

mod record;

use std::{
    collections::HashMap,
    path::Path,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex, MutexGuard, PoisonError, Weak,
    },
};

use rho_protocol as wire;
use rho_sdk::SessionId;

pub(crate) use self::record::Sighting;
use self::record::{InFlight, LoadId, Record};
use crate::{app::session_files::SessionFiles, config_writer::WriteDurability};

/// The format of a record file. A change to [`Record`]'s shape that an
/// older rho would misread bumps it.
const RECORD_VERSION: u32 = 1;

/// Every session's record of its ended background work.
pub(super) struct BackgroundHistory {
    /// `None` when the directory could not be made: records then live only
    /// as long as their session is loaded.
    files: Option<SessionFiles>,
    /// The record the live loads of each session share (see the module
    /// docs).
    loads: Mutex<HashMap<SessionId, Weak<SessionHistory>>>,
}

/// One session's record, shared by its live loads.
struct SessionHistory {
    session: SessionId,
    state: Mutex<State>,
    /// The id the next load to share the record takes.
    next_load: AtomicU64,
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
        Self {
            files,
            loads: Mutex::default(),
        }
    }

    /// A new load's hold on `session`'s record: the one another live load
    /// shares, or the one in its file.
    pub(super) fn load(&self, session: &SessionId) -> LoadHistory {
        let mut loads = self.loads();
        loads.retain(|_, history| history.strong_count() > 0);
        let history = match loads.get(session).and_then(Weak::upgrade) {
            Some(history) => history,
            None => {
                let (record, lost) = self.read(session).reopened();
                let state = State {
                    record,
                    files: self.files.clone(),
                };
                if lost {
                    state.save(session);
                }
                let history = Arc::new(SessionHistory {
                    session: session.clone(),
                    state: Mutex::new(state),
                    next_load: AtomicU64::new(0),
                });
                loads.insert(session.clone(), Arc::downgrade(&history));
                history
            }
        };
        let load = LoadId(history.next_load.fetch_add(1, Ordering::Relaxed));
        LoadHistory { history, load }
    }

    /// `rho/session/background/ended` for `session`.
    pub(super) fn ended(&self, session: &SessionId) -> wire::SessionBackgroundEndedResponse {
        let loaded = self.loads().get(session).and_then(Weak::upgrade);
        match loaded {
            Some(history) => history.state().record.listing(InFlight::Running),
            None => self.read(session).listing(InFlight::Lost),
        }
    }

    /// Forgets deleted `session`'s record, and deletes its file.
    pub(super) fn forget(&self, session: &SessionId) {
        if let Some(history) = self.loads().remove(session).and_then(|load| load.upgrade()) {
            history.state().files = None;
        }
        let Some(files) = &self.files else {
            return;
        };
        if let Err(error) = files.forget(session) {
            tracing::warn!(%session, %error, "could not delete the session's ended background work");
        }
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
}

impl Drop for LoadHistory {
    fn drop(&mut self) {
        let mut state = self.history.state();
        if state.record.unload(self.load) {
            state.save(&self.history.session);
        }
    }
}

impl SessionHistory {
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
