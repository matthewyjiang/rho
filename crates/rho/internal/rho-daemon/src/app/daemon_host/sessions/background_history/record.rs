//! One session's record of its background work: what runs, as last seen,
//! and what ended, newest last, bounded by [`ENDED_PER_SESSION`]. A load
//! of the session owns the runs it saw start, so only it decides they
//! ended out of sight.

use std::{
    collections::{HashSet, VecDeque},
    time::Instant,
};

use rho_protocol as wire;
use rho_sdk::SessionId;
use serde::{Deserialize, Serialize};

use rho_other_agents::subagent::RunState;
use rho_sessions::app::{
    lost_processes::{LostEnd, LostKind, LostProcess},
    lost_subagents::{LostSubagent, SubagentEnd},
    lost_work::LostWork,
};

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
    process_title: Option<String>,
    work: wire::BackgroundWork,
    started: Instant,
    /// What work whose end the agent does not have is to its session.
    untold: Option<LostKind>,
    /// Someone asked for the work's stop.
    stop_asked: bool,
}

impl Sighting {
    pub(crate) fn new(work: wire::BackgroundWork, started: Instant) -> Self {
        Self {
            work,
            started,
            process_title: None,
            untold: None,
            stop_asked: false,
        }
    }

    pub(crate) fn process_title(self, process_title: Option<String>) -> Self {
        Self {
            process_title,
            ..self
        }
    }

    /// Whether someone asked for the stop of this work, so that its
    /// session's shutdown is not what ends it.
    pub(crate) fn stop_asked(self, stop_asked: bool) -> Self {
        Self { stop_asked, ..self }
    }

    /// The agent does not have the end of this work, a `kind` of its
    /// session's.
    pub(crate) fn untold(self, kind: LostKind) -> Self {
        Self {
            untold: Some(kind),
            ..self
        }
    }
}

/// Work whose agent has yet to be told how it ended, kept so that a later
/// daemon tells it (see `app::lost_work`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Untold {
    kind: LostKind,
    /// The daemon ended it, as it stopped or restarted.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    by_daemon: bool,
    /// It waits for the session's next turn: a client had asked that its
    /// results do, or an idle unload left it untold.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    held: bool,
}

/// Whether the daemon runs on, or is ending: what it takes from a session
/// then, a later daemon tells the session's agent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DaemonPhase {
    Running,
    Ending,
}

/// One piece of work as recorded.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Entry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    process_title: Option<String>,
    work: wire::BackgroundWork,
    /// Unix seconds when the daemon first saw it.
    started_at: u64,
    /// Unix seconds when the daemon saw it end; `None` while it runs, and
    /// for work lost from sight ([`wire::BackgroundStatus::Lost`]).
    ended_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    untold: Option<Untold>,
    /// The run a live load saw running, until it ended and the agent was
    /// told; `None` for a run read from the file, which no live load has.
    #[serde(skip)]
    run: Option<Run>,
}

pub(super) type WorkId = (wire::BackgroundItem, u64);

impl Entry {
    fn id(&self) -> WorkId {
        (self.work.item.clone(), self.started_at)
    }

    fn listed(&self) -> wire::EndedBackgroundWork {
        let mut ended =
            wire::EndedBackgroundWork::new(self.work.clone(), self.started_at, self.ended_at);
        ended.process_title.clone_from(&self.process_title);
        ended
    }

    /// The same work, ended out of the daemon's sight.
    fn lost(mut self) -> Self {
        self.work.status = wire::BackgroundStatus::Lost;
        self.work.exit_code = None;
        self.ended_at = None;
        self.run = None;
        self
    }

    /// What its agent has yet to be told of it, for work no live load has.
    fn untold_work(&self) -> Option<LostWork> {
        let untold = self.untold.filter(|_| self.run.is_none())?;
        match &self.work.item {
            wire::BackgroundItem::Process { id } => {
                Some(LostWork::Process(self.untold_process(id, untold)))
            }
            wire::BackgroundItem::Workflow { run } => Some(LostWork::Workflow {
                run: run.clone(),
                status: self.work.status,
                held: untold.held,
            }),
            wire::BackgroundItem::Subagent { run, session } => Some(LostWork::Subagent(Box::new(
                self.untold_subagent(run, session.as_ref(), untold),
            ))),
            _ => None,
        }
    }

    fn untold_subagent(
        &self,
        run: &str,
        session: Option<&wire::SessionId>,
        untold: Untold,
    ) -> LostSubagent {
        use wire::BackgroundStatus as Status;
        let end = match self.work.status {
            _ if untold.by_daemon => SubagentEnd::ByDaemon,
            Status::Completed => SubagentEnd::Finished(RunState::Ok),
            Status::Failed => SubagentEnd::Finished(RunState::Error),
            Status::Cancelled => SubagentEnd::Finished(RunState::Stopped),
            Status::Running | Status::Lost | Status::Unknown => SubagentEnd::OutOfSight,
            _ => SubagentEnd::OutOfSight,
        };
        let session = session.map(|session| SessionId::from_string(session.to_string()));
        LostSubagent {
            run: run.to_owned(),
            task: self.work.title.clone(),
            session: session.and_then(Result::ok),
            held: untold.held,
            end,
            saved: None,
        }
    }

    fn untold_process(&self, id: &str, untold: Untold) -> LostProcess {
        use wire::BackgroundStatus as Status;
        let end = match self.work.status {
            _ if untold.by_daemon => LostEnd::ByDaemon { at: self.ended_at },
            Status::Completed => LostEnd::Exited(self.work.exit_code),
            Status::Failed => LostEnd::Failed,
            Status::Cancelled => LostEnd::Stopped,
            // Still running as its daemon died, or in a status only a later
            // rho knows.
            Status::Running | Status::Lost | Status::Unknown => LostEnd::OutOfSight,
            _ => LostEnd::OutOfSight,
        };
        LostProcess {
            id: id.to_owned(),
            command: self.work.title.clone(),
            kind: untold.kind,
            held: untold.held,
            end,
        }
    }

    /// Its agent has its end, or no later daemon is to tell it.
    fn settle(&mut self) {
        self.untold = None;
        self.run = None;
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
    /// Whether a client asked that the session's results wait for its next
    /// turn, which each untold entry keeps for a later daemon too.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    held: bool,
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
    ///
    /// A subagent that its session's shutdown ended is listed lost, as nobody
    /// cancelled it.
    ///
    /// Work it saw end stays untold while its sightings say so, for a
    /// later daemon to tell. One the tools keep no more is dropped with its
    /// result, as ever.
    pub(super) fn observe(&mut self, load: LoadId, sightings: &[Sighting], now: u64) -> bool {
        let mut changed = false;
        let mut sighted = HashSet::new();
        for Sighting {
            process_title,
            work,
            started,
            untold,
            stop_asked,
        } in sightings
        {
            // Nobody asked for its stop, so its session's shutdown ended it.
            let by_daemon = work.status == wire::BackgroundStatus::Cancelled && !stop_asked;
            let mut work = work.clone();
            if by_daemon && matches!(work.item, wire::BackgroundItem::Subagent { .. }) {
                work.status = wire::BackgroundStatus::Lost;
            }
            let ended_at = (work.status != wire::BackgroundStatus::Lost).then_some(now);
            let untold_end = untold.map(|kind| Untold {
                kind,
                by_daemon,
                held: self.held,
            });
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
                    if entry.work != work {
                        entry.work = work;
                        changed = true;
                    }
                }
                (Some(at), false) => {
                    let mut entry = self.running.remove(at);
                    entry.work = work;
                    entry.ended_at = ended_at;
                    entry.untold = untold_end;
                    if entry.untold.is_none() {
                        entry.run = None;
                    }
                    self.push_ended(entry);
                    changed = true;
                }
                (None, running) => {
                    if !self.recorded.insert(run.clone()) {
                        if untold.is_none() {
                            changed |= self.settle_ended(|ended| *ended == run);
                        }
                        sighted.insert(run);
                        continue;
                    }
                    let entry = Entry {
                        process_title: process_title.clone(),
                        work,
                        started_at: now,
                        ended_at: ended_at.filter(|_| !running),
                        untold: untold_end,
                        run: (running || untold.is_some()).then(|| run.clone()),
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
        let kept_no_more = |run: &Run| run.load == load && !sighted.contains(run);
        let settled = self.settle_ended(kept_no_more);
        self.lose(gone, DaemonPhase::Running) || settled || changed
    }

    /// `load` is gone: the runs it saw running and never saw end ended out
    /// of sight. Only a daemon that is ending leaves what the agent was not
    /// told to a later one. Whether that changed the record.
    pub(super) fn unload(&mut self, load: LoadId, phase: DaemonPhase) -> bool {
        self.recorded.retain(|run| run.load != load);
        let settled = match phase {
            DaemonPhase::Running => self.settle_ended(|run| run.load == load),
            DaemonPhase::Ending => false,
        };
        let of_load = |entry: &Entry| entry.run.as_ref().is_some_and(|run| run.load == load);
        self.lose(of_load, phase) || settled
    }

    /// `load` is about to go while the daemon runs on: the ends of its work
    /// the agent was not told of wait for its next turn, and wake nobody.
    /// Returns them.
    pub(super) fn keep_untold(&mut self, load: LoadId) -> Vec<LostWork> {
        let mut kept = Vec::new();
        for entry in &mut self.ended {
            let of_load = entry.run.as_ref().is_some_and(|run| run.load == load);
            if let Some(untold) = entry.untold.as_mut().filter(|_| of_load) {
                untold.held = true;
                entry.run = None;
                kept.extend(entry.untold_work());
            }
        }
        kept
    }

    /// Whether a client asked that the session's results wait for its next
    /// turn, which a later daemon keeps to for what this one leaves untold,
    /// an earlier one's included. Whether that changed the record.
    pub(super) fn set_held(&mut self, held: bool) -> bool {
        let mut changed = std::mem::replace(&mut self.held, held) != held;
        for entry in self.running.iter_mut().chain(&mut self.ended) {
            if let Some(untold) = &mut entry.untold {
                changed |= std::mem::replace(&mut untold.held, held) != held;
            }
        }
        changed
    }

    pub(super) fn held(&self) -> bool {
        self.held
    }

    /// Only this daemon's runs can grant a wake. Older entries have no live run.
    pub(super) fn handoff(&self) -> Vec<WorkId> {
        self.ended
            .iter()
            .chain(&self.running)
            .filter(|entry| {
                entry.run.is_some()
                    && entry
                        .untold
                        .is_some_and(|end| end.kind == LostKind::Task && !end.held)
            })
            .map(Entry::id)
            .collect()
    }

    /// What an earlier daemon left untold. Only what is in its `handoff` may
    /// wake the session; the rest is held for the next turn.
    pub(super) fn recover(&self, handoff: &[WorkId]) -> Vec<LostWork> {
        let entries = self.ended.iter().chain(&self.running);
        let untold = entries.filter_map(|entry| {
            let mut work = entry.untold_work()?;
            if !handoff.contains(&entry.id()) {
                work.set_held(true);
            }
            Some(work)
        });
        untold.collect()
    }

    #[cfg(test)]
    /// The work the agent has yet to be told of that no live load has.
    pub(super) fn untold(&self) -> Vec<LostWork> {
        let entries = self.ended.iter().chain(&self.running);
        entries.filter_map(Entry::untold_work).collect()
    }

    /// The agent was told of `work`. Whether that changed the record.
    pub(super) fn tell(&mut self, work: &[LostWork]) -> bool {
        let mut changed = false;
        for entry in self.running.iter_mut().chain(&mut self.ended) {
            let is_told = entry
                .untold_work()
                .is_some_and(|untold| work.iter().any(|told| told.is_same(&untold)));
            if is_told {
                entry.untold = None;
                changed = true;
            }
        }
        changed
    }

    /// Settles the ended work of a live load whose run `settles`. Whether
    /// there was any.
    fn settle_ended(&mut self, settles: impl Fn(&Run) -> bool) -> bool {
        let mut changed = false;
        for entry in &mut self.ended {
            if entry.run.as_ref().is_some_and(&settles) {
                entry.settle();
                changed = true;
            }
        }
        changed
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

    /// Moves the runs `gone` picks to the ended work, lost: untold only by
    /// a daemon that is ending. Whether any were.
    fn lose(&mut self, gone: impl Fn(&Entry) -> bool, phase: DaemonPhase) -> bool {
        let (lost, running) = std::mem::take(&mut self.running)
            .into_iter()
            .partition::<Vec<_>, _>(|entry| gone(entry));
        self.running = running;
        let changed = !lost.is_empty();
        for mut entry in lost {
            if phase == DaemonPhase::Running {
                entry.untold = None;
            }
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
