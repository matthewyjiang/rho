//! One session's record of its background work: what runs, as last seen,
//! and what ended, newest last, bounded by [`ENDED_PER_SESSION`]. A load
//! of the session owns the runs it saw start, so only it decides they
//! ended out of sight.

use std::{
    collections::{HashSet, VecDeque},
    time::Instant,
};

use rho_protocol as wire;
use serde::{Deserialize, Serialize};

/// How many ended pieces of background work the daemon keeps per session.
///
/// Measured on a heavy user's rho home (2026-12-06): of 2136 saved sessions,
/// 271 started background work (process starts, workflow runs and `agent`
/// calls in their transcripts), 6 at the median, 26 at p90, 106 at p99, and
/// 609 at most, over the session's whole life. 1000 keeps every one of them
/// whole with room to spare, so the cap trips only on a session busier than
/// any seen. A piece is its title (a process's command line: 296 bytes at
/// the median, 2433 at most, over 2850 starts) and some 300 bytes more in
/// the file, so a full record of median titles is a 0.6 MB file, and one of
/// the longest titles only a 2.7 MB file and a 2.6 MB answer, a sixth of
/// `MAX_LINE_BYTES`.
const ENDED_PER_SESSION: u32 = 1000;

/// What names a piece of work: its kind and the id the session gave it. A
/// subagent gains its session partway through its run, and stays the same
/// run. A resumed workflow and a followed-up subagent run again under the
/// same id; [`Run`] tells their runs apart.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum WorkKey {
    Process(String),
    Workflow(String),
    Subagent(String),
}

impl WorkKey {
    /// `None` for a kind this daemon does not know, which it never records.
    fn of(item: &wire::BackgroundItem) -> Option<Self> {
        match item {
            wire::BackgroundItem::Process { id } => Some(Self::Process(id.clone())),
            wire::BackgroundItem::Workflow { run } => Some(Self::Workflow(run.clone())),
            wire::BackgroundItem::Subagent { run, .. } => Some(Self::Subagent(run.clone())),
            _ => None,
        }
    }
}

/// One load of a session, among the loads that shared its record.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct LoadId(pub(super) u64);

/// One run of a piece of work: the load whose tools ran it, the work, and
/// when this run started, as those tools tell it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Run {
    load: LoadId,
    key: WorkKey,
    started: Instant,
}

/// One piece of work as a load's tools keep it now: what clients see, and
/// when its latest run started.
#[derive(Clone, Debug)]
pub(crate) struct Sighting {
    work: wire::BackgroundWork,
    started: Instant,
}

impl Sighting {
    pub(crate) fn new(work: wire::BackgroundWork, started: Instant) -> Self {
        Self { work, started }
    }
}

/// One piece of work as recorded.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Entry {
    work: wire::BackgroundWork,
    /// Unix seconds when the daemon first saw it.
    started_at: u64,
    /// Unix seconds when the daemon saw it end; `None` while it runs, and
    /// for work lost from sight ([`wire::BackgroundStatus::Lost`]).
    ended_at: Option<u64>,
    /// The run a live load saw running; `None` once ended, and for a run
    /// read from the file, which no live load has.
    #[serde(skip)]
    run: Option<Run>,
}

impl Entry {
    fn listed(&self) -> wire::EndedBackgroundWork {
        wire::EndedBackgroundWork::new(self.work.clone(), self.started_at, self.ended_at)
    }

    /// The same work, ended out of the daemon's sight.
    fn lost(mut self) -> Self {
        self.work.status = wire::BackgroundStatus::Lost;
        self.work.exit_code = None;
        self.ended_at = None;
        self.run = None;
        self
    }
}

/// What a session's record says of the runs it saw running, when no live
/// load says otherwise.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum InFlight {
    /// A live load runs them: they are not listed.
    Running,
    /// No load of the session is alive, as after the daemon died with the
    /// session loaded: they ended out of sight, and are listed lost.
    Lost,
}

/// One session's background work, as its file keeps it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Record {
    /// Runs seen running and not yet seen ending, in the order first seen.
    running: Vec<Entry>,
    /// Ended work, in the order the daemon saw it end; at most
    /// [`ENDED_PER_SESSION`].
    ended: VecDeque<Entry>,
    /// How many ended entries were dropped to keep at most
    /// [`ENDED_PER_SESSION`].
    #[serde(default)]
    dropped: u64,
    /// Every run a live load recorded, dropped entries included, so a run
    /// its tools still keep after it ended is not recorded again. Not
    /// saved: a new load's tools keep none of an earlier load's runs.
    #[serde(skip)]
    recorded: HashSet<Run>,
}

impl Record {
    /// The record as loaded from its file, when no load of the session is
    /// alive: what the file says ran ended out of the daemon's sight, as
    /// the daemon stopped or died while it ran. Whether that changed it.
    pub(super) fn reopened(mut self) -> (Self, bool) {
        let lost = !self.running.is_empty();
        for entry in std::mem::take(&mut self.running) {
            self.push_ended(entry.lost());
        }
        (self, lost)
    }

    /// Takes in `sightings`, all `load`'s tools keep of the session's work
    /// now, seen at unix second `now`: records what started and what ended
    /// since the load's last look, and takes the latest title and subagent
    /// session of what runs. A run of `load`'s that its tools keep no more,
    /// as one a resume replaced before the look, or one in a tool set a
    /// reconfigure replaced, ended out of sight. Whether that changed the
    /// record.
    pub(super) fn observe(&mut self, load: LoadId, sightings: &[Sighting], now: u64) -> bool {
        let mut changed = false;
        let mut sighted = HashSet::new();
        for Sighting { work, started } in sightings {
            let Some(key) = WorkKey::of(&work.item) else {
                continue;
            };
            let run = Run {
                load,
                key,
                started: *started,
            };
            let running = self
                .running
                .iter()
                .position(|entry| entry.run.as_ref() == Some(&run));
            match (running, work.status.is_running()) {
                (Some(at), true) => {
                    let entry = &mut self.running[at];
                    if entry.work != *work {
                        entry.work = work.clone();
                        changed = true;
                    }
                }
                (Some(at), false) => {
                    let mut entry = self.running.remove(at);
                    entry.work = work.clone();
                    entry.ended_at = Some(now);
                    entry.run = None;
                    self.push_ended(entry);
                    changed = true;
                }
                (None, running) => {
                    if !self.recorded.insert(run.clone()) {
                        continue;
                    }
                    let entry = Entry {
                        work: work.clone(),
                        started_at: now,
                        ended_at: (!running).then_some(now),
                        run: running.then(|| run.clone()),
                    };
                    if running {
                        self.running.push(entry);
                    } else {
                        self.push_ended(entry);
                    }
                    changed = true;
                }
            }
            sighted.insert(run);
        }
        let gone = |entry: &Entry| {
            entry
                .run
                .as_ref()
                .is_some_and(|run| run.load == load && !sighted.contains(run))
        };
        self.lose(gone) || changed
    }

    /// `load` is gone: the runs it saw running and never saw end ended out
    /// of sight. Whether that changed the record.
    pub(super) fn unload(&mut self, load: LoadId) -> bool {
        self.recorded.retain(|run| run.load != load);
        self.lose(|entry| entry.run.as_ref().is_some_and(|run| run.load == load))
    }

    /// What [`wire::SESSION_BACKGROUND_ENDED`] answers: the newest ended
    /// work, then, when no load of the session is alive, the runs this
    /// record saw running, lost.
    pub(super) fn listing(&self, in_flight: InFlight) -> wire::SessionBackgroundEndedResponse {
        let lost: &[Entry] = match in_flight {
            InFlight::Running => &[],
            InFlight::Lost => &self.running,
        };
        let lost = lost.iter().map(|entry| entry.clone().lost().listed());
        let mut work: Vec<_> = self.ended.iter().map(Entry::listed).chain(lost).collect();
        let beyond = work.len().saturating_sub(kept());
        work.drain(..beyond);
        let dropped = self.dropped + beyond as u64;
        wire::SessionBackgroundEndedResponse::new(work, dropped, ENDED_PER_SESSION)
    }

    /// Moves the runs `gone` picks to the ended work, lost. Whether any
    /// were.
    fn lose(&mut self, gone: impl Fn(&Entry) -> bool) -> bool {
        let (lost, running) = std::mem::take(&mut self.running)
            .into_iter()
            .partition::<Vec<_>, _>(|entry| gone(entry));
        self.running = running;
        let changed = !lost.is_empty();
        for entry in lost {
            self.push_ended(entry.lost());
        }
        changed
    }

    fn push_ended(&mut self, entry: Entry) {
        self.ended.push_back(entry);
        while self.ended.len() > kept() {
            self.ended.pop_front();
            self.dropped += 1;
        }
    }
}

/// [`ENDED_PER_SESSION`] as a length.
fn kept() -> usize {
    usize::try_from(ENDED_PER_SESSION).unwrap_or(usize::MAX)
}

#[cfg(test)]
#[path = "record_tests.rs"]
mod tests;
