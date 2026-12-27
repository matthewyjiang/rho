//! What a trigger keeps for each item of its lines: the run that waits and the
//! last one. A trigger without `per_item` has one item, the empty one.

use rho_protocol::{SessionId, Trigger, TriggerTarget};
use serde::{Deserialize, Serialize};

use super::{
    limits::RecentRuns,
    run::{LastRun, Opening, Pending, RunTurn},
};
use crate::control_chars::{escape_controls, LineBreaks};

/// The most items of one trigger with a session of their own.
pub(super) const ITEMS: usize = 200;

/// The longest item, which the title of its session shows.
const ITEM_CHARS: usize = 80;

/// The first word of `line`, which is not empty: what its session is found by.
pub(super) fn item_of(line: &str) -> String {
    let word = line.split_whitespace().next().unwrap_or_default();
    let shown = escape_controls(word, LineBreaks::Escape);
    shown.chars().take(ITEM_CHARS).collect()
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Lane {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(super) item: String,
    /// The run no turn has read yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) pending: Option<Pending>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) last_run: Option<LastRun>,
    /// The last run before that one whose turn did not finish. It takes the
    /// place of the one before it for good, also when Rho then continues it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) last_failure: Option<LastRun>,
}

impl Lane {
    /// The session that is to take the pending run of `trigger`, once there
    /// is one: with items, also the one that took the run before.
    pub(super) fn destination<'a>(&'a self, trigger: &'a Trigger) -> Option<&'a SessionId> {
        if let TriggerTarget::Session { session } = &trigger.target {
            return Some(session);
        }
        let opened = self.pending.as_ref().and_then(|run| run.session.as_ref());
        let last = self.last_run.as_ref().filter(|_| trigger.per_item);
        opened.or(last.map(|run| &run.session))
    }

    /// A run with `text`, due at `due`, waits from now on, or joins the one
    /// that already does, and counts among `runs`.
    pub(super) fn wait_with(
        &mut self,
        text: &str,
        due: Option<u64>,
        runs: &mut RecentRuns,
        now: u64,
    ) {
        match &mut self.pending {
            Some(pending) => pending.join(text, due),
            None => self.pending = Some(Pending::new(text.to_owned(), due)),
        }
        self.count(runs, now);
    }

    /// The pending run, whose session could not be opened, waits for one again.
    pub(super) fn try_again(&mut self, runs: &mut RecentRuns, now: u64) {
        if let Some(pending) = &mut self.pending {
            pending.start_again();
        }
        self.count(runs, now);
    }

    /// Counts the pending run among `runs`, once.
    pub(super) fn count(&mut self, runs: &mut RecentRuns, now: u64) {
        if let Some(pending) = self.pending.as_mut().filter(|run| !run.counted) {
            pending.counted = true;
            runs.record(pending.counts_from(now), now);
        }
    }

    pub(super) fn waits(&self) -> bool {
        self.pending.as_ref().is_some_and(Pending::waits)
    }

    pub(super) fn waits_until(&self, now: u64) -> Option<u64> {
        self.pending.as_ref()?.waits_until(now)
    }

    pub(super) fn not_opened(&self) -> Option<String> {
        self.pending.as_ref()?.not_opened()
    }

    /// Whether its session, which could not be opened, may be tried again at
    /// `now`.
    pub(super) fn is_to_retry(&self, now: u64) -> bool {
        self.waits_until(now).is_none() && self.pending.as_ref().is_some_and(Pending::is_to_retry)
    }

    /// `session` is gone, and its run is tried again at `retry_from`, if at
    /// all. Says whether that left a run without one.
    pub(super) fn forget(&mut self, session: &SessionId, retry_from: Option<u64>) -> bool {
        self.last_run.take_if(|run| &run.session == session);
        self.last_failure.take_if(|run| &run.session == session);
        self.pending
            .as_mut()
            .is_some_and(|run| run.forget(session, retry_from))
    }

    /// A turn read `run`, which is the last one now.
    pub(super) fn taken(&mut self, run: LastRun) {
        let before = self.last_run.replace(run);
        if let Some(failure) = before.filter(LastRun::failed) {
            self.last_failure = Some(failure);
        }
    }

    /// The last run, and the one before it that failed last.
    pub(super) fn read_runs(&self) -> impl Iterator<Item = &LastRun> {
        [&self.last_run, &self.last_failure].into_iter().flatten()
    }

    fn read_runs_mut(&mut self) -> impl Iterator<Item = &mut LastRun> {
        [&mut self.last_run, &mut self.last_failure]
            .into_iter()
            .flatten()
    }

    /// The turn of `session` under way ended so.
    pub(super) fn turn_ended(&mut self, session: &SessionId, turn: &RunTurn) {
        for run in self.read_runs_mut() {
            if run.is_under_way_in(session) {
                run.turn = turn.clone();
            }
        }
        // Cut off by a stop of Rho, then continued and finished.
        self.last_failure.take_if(|run| run.turn == RunTurn::Done);
    }

    /// Rho continues `turn`, which its stop cut off.
    pub(super) fn continued(&mut self, turn: &rho_protocol::TurnId) {
        for run in self.read_runs_mut() {
            if matches!(&run.turn, RunTurn::CutOff(cut_off) if cut_off == turn) {
                run.turn = RunTurn::UnderWay;
            }
        }
    }

    fn is_empty(&self) -> bool {
        self.pending.is_none() && self.last_run.is_none()
    }

    /// Whether forgetting it would lose a run, or the end of one.
    fn is_at_work(&self) -> bool {
        let waits = self.pending.as_ref().is_some_and(|run| !run.is_given_up());
        let runs = |run: &LastRun| run.turn == RunTurn::UnderWay;
        waits || self.last_run.as_ref().is_some_and(runs)
    }
}

/// Every item's lane. Those with an item are in the order their runs came, which
/// is the one their sessions open in.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Lanes {
    /// The empty item's, which stays unused in a trigger with `per_item`. Its
    /// fields are the trigger's own in the state file, as before items.
    #[serde(flatten)]
    shared: Lane,
    #[serde(default, rename = "items", skip_serializing_if = "Vec::is_empty")]
    per_item: Vec<Lane>,
}

impl Lanes {
    pub(super) fn iter(&self) -> impl Iterator<Item = &Lane> {
        std::iter::once(&self.shared).chain(&self.per_item)
    }

    pub(super) fn iter_mut(&mut self) -> impl Iterator<Item = &mut Lane> {
        std::iter::once(&mut self.shared).chain(&mut self.per_item)
    }

    /// Those of items, in order.
    pub(super) fn items(&self) -> std::slice::Iter<'_, Lane> {
        self.per_item.iter()
    }

    pub(super) fn get(&self, item: &str) -> Option<&Lane> {
        self.iter().find(|lane| lane.item == item)
    }

    pub(super) fn get_mut(&mut self, item: &str) -> Option<&mut Lane> {
        self.iter_mut().find(|lane| lane.item == item)
    }

    pub(super) fn shared(&self) -> &Lane {
        &self.shared
    }

    pub(super) fn shared_mut(&mut self) -> &mut Lane {
        &mut self.shared
    }

    /// The one whose run waits for what comes of `opening`.
    pub(super) fn waiting_on(&mut self, opening: Opening) -> Option<&mut Lane> {
        let of_run = |lane: &Lane| lane.pending.as_ref()?.opening;
        self.iter_mut().find(|lane| of_run(lane) == Some(opening))
    }

    /// The one news of `item` goes to, behind those with a run already unless
    /// it is one of them.
    pub(super) fn for_news(&mut self, item: &str) -> &mut Lane {
        if item.is_empty() {
            return &mut self.shared;
        }
        let at = self.per_item.iter().position(|lane| lane.item == item);
        let at = match at {
            Some(at) if self.per_item[at].pending.is_some() => at,
            at => {
                let lane = at.map(|at| self.per_item.remove(at));
                self.per_item.push(lane.unwrap_or_else(|| Lane {
                    item: item.to_owned(),
                    ..Lane::default()
                }));
                self.per_item.len() - 1
            }
        };
        &mut self.per_item[at]
    }

    /// Whether one more item fits, once the one quiet for longest is forgotten
    /// if there are [`ITEMS`].
    pub(super) fn make_room(&mut self) -> bool {
        if self.per_item.len() < ITEMS {
            return true;
        }
        let quiet = self.per_item.iter().enumerate();
        let quiet = quiet
            .filter(|(_, lane)| !lane.is_at_work())
            .min_by_key(|(_, lane)| lane.last_run.as_ref().map(|run| run.at))
            .map(|(at, _)| at);
        quiet.map(|at| self.per_item.remove(at)).is_some()
    }

    pub(super) fn drop_empty(&mut self) {
        self.per_item.retain(|lane| !lane.is_empty());
    }

    /// The bytes of what waits, for all items together.
    pub(super) fn waiting_bytes(&self) -> usize {
        let waiting = self.iter().filter_map(|lane| lane.pending.as_ref());
        waiting.map(|run| run.text.len()).sum()
    }

    /// The runs that are to come and don't count yet.
    pub(super) fn owed(&self) -> usize {
        let pending = self.iter().filter_map(|lane| lane.pending.as_ref());
        pending.filter(|run| run.is_owed()).count()
    }
}

#[cfg(test)]
#[path = "lane_tests.rs"]
mod tests;
