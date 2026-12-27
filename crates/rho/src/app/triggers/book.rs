//! Every trigger and where it stands, without the clock, the disk or the
//! sessions: [`super::Triggers`] hands it what those say, and saves it when
//! a change says so.

use std::{collections::BTreeSet, path::PathBuf};

use chrono::TimeZone;
use rho_protocol::{
    JobState, PermissionMode, SessionId, Trigger, TriggerList, TriggerTarget, TriggerTime, TurnId,
};
use serde::{Deserialize, Deserializer, Serialize};

use crate::caller_context::ModeCap;

use super::{
    due::{Look, Since},
    lane::Lane,
    limits::{admit_trigger, LimitReached, SHORTEST_EVERY, TRIGGERS},
    record::{parse, runs_at, By, Check, HeldTrigger, Record, Refused, Saved},
    rights::{permit_limit, Rights},
    run::{LastRun, Opened, Opening, Pending, Run, RunTurn},
    seen::{fitted, Seen},
};

/// The seconds between the starts of triggers that are due together, so that
/// they don't all open sessions and call models at once. As long as it can
/// be for a machine with every trigger it may have, each due every minute,
/// to start them all in that minute: 60 / 25, in whole seconds.
pub(crate) const START_GAP: u64 = SHORTEST_EVERY / TRIGGERS as u64;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Book {
    /// By name.
    #[serde(deserialize_with = "not_yet_taken")]
    triggers: Vec<Record>,
    /// The sessions a turn of which took a trigger's run since a person last
    /// spoke there, and those one of them sent a message since. What the run
    /// brought may be written by anyone, so their agents add and change no
    /// trigger.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    triggered: BTreeSet<SessionId>,
    /// When the clock last started a trigger.
    #[serde(skip)]
    started: Option<u64>,
    /// The last session opened for a run.
    #[serde(skip)]
    last_opening: Opening,
    /// The last run of a one-time trigger a turn read, and that trigger's
    /// name, for who ran it by hand and has yet to hear which session has it.
    #[serde(skip)]
    last_once: Option<(String, LastRun)>,
}

/// The saved triggers, without the one-time ones a turn took: Rho 3.36 kept
/// those, marked `claimed`, and they must not run again.
fn not_yet_taken<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<Record>, D::Error> {
    #[derive(Deserialize)]
    struct Kept {
        claimed: Option<SessionId>,
        #[serde(flatten)]
        record: Record,
    }
    let kept = Vec::<Kept>::deserialize(deserializer)?.into_iter();
    Ok(kept
        .filter(|kept| kept.claimed.is_none())
        .map(|kept| kept.record)
        .collect())
}

/// What running a trigger takes next.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Step {
    /// Its check, whose output goes to [`Book::checked`].
    Check(Check),
    /// Nothing: a run of the trigger waits for a session.
    Waits { name: String, item: String },
    /// Nothing, as it brings no line for any item.
    Nothing,
}

/// What [`Book::checked`] made of a check's output.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Checked {
    /// New lines wait for a session: the first of them for that of `item`,
    /// empty for a trigger without items.
    Waits {
        item: String,
    },
    Nothing,
}

/// A run that waits for a session to be opened, or loaded, to take it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Undelivered {
    pub(crate) name: String,
    /// Whose lines it brings; empty for a trigger without items.
    pub(crate) item: String,
    pub(crate) to: Destination,
}

impl Undelivered {
    /// What a new session opened for it is named.
    pub(crate) fn title(&self) -> String {
        match self.item.as_str() {
            "" => self.name.clone(),
            item => format!("{} · {item}", self.name),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Destination {
    /// This one, which exists.
    Session(SessionId),
    New {
        session: NewSession,
        /// The session of the run before.
        last: Option<SessionId>,
    },
}

/// The session to open for a run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct NewSession {
    pub(crate) folder: PathBuf,
    /// The agent its trigger names, if not the default one.
    pub(crate) agent: Option<String>,
    /// The mode its trigger names, if any.
    pub(crate) permission_mode: Option<PermissionMode>,
    /// The session whose agent added its trigger, which starts it.
    pub(crate) parent: Option<SessionId>,
    /// The most permissive mode it may open in, if its trigger has one.
    pub(crate) max_mode: Option<ModeCap>,
}

/// Where a run started by hand is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Placed {
    /// Its session is to take it, or took it.
    In(SessionId),
    /// It goes to this session, which is opened first if it isn't loaded.
    Unheard(SessionId),
    /// Its session could not be opened.
    NotOpened(String),
    /// No session is chosen yet; `last` is the one of the run before.
    Nowhere { last: Option<SessionId> },
}

impl Book {
    /// Older daemons ignore explicit choices and the ceiling on new sessions,
    /// including the one inferred for triggers saved before `max_mode`.
    pub(super) fn requires_trigger_limits(&self) -> bool {
        self.triggers.iter().any(|record| {
            record.trigger.agent.is_some()
                || record.trigger.permission_mode.is_some()
                || (matches!(record.trigger.target, TriggerTarget::Workspace { .. })
                    && (record.added_by.is_some() || record.max_mode.is_some()))
        })
    }

    /// Older daemons would send every item's lines to one session, and forget
    /// the items.
    pub(super) fn has_items(&self) -> bool {
        self.triggers.iter().any(|record| record.trigger.per_item)
    }

    pub(super) fn has_unknown_kind(&self) -> bool {
        self.triggers.iter().any(|record| {
            matches!(
                record.trigger.when,
                Some(rho_protocol::TriggerTime::Unknown)
            ) || matches!(record.trigger.target, TriggerTarget::Unknown)
                || matches!(record.trigger.when, Some(TriggerTime::Once { .. }))
                    != record.once.is_some()
        })
    }

    pub(super) fn has_once(&self) -> bool {
        self.triggers.iter().any(|record| record.once.is_some())
    }

    /// The book as a daemon that just started has it.
    pub(super) fn after_restart(mut self) -> Self {
        self.triggers = self
            .triggers
            .into_iter()
            .map(Record::after_restart)
            .collect();
        self
    }

    pub(super) fn is_empty(&self) -> bool {
        self.triggers.is_empty()
    }

    fn get(&self, name: &str) -> Result<&Record, Refused> {
        self.triggers
            .iter()
            .find(|record| record.trigger.name == name)
            .ok_or_else(|| Refused::NotFound(name.to_owned()))
    }

    fn get_mut(&mut self, name: &str) -> Result<&mut Record, Refused> {
        self.triggers
            .iter_mut()
            .find(|record| record.trigger.name == name)
            .ok_or_else(|| Refused::NotFound(name.to_owned()))
    }

    /// The trigger `name`, as it was set.
    pub(super) fn saved(&self, name: &str) -> Result<Saved, Refused> {
        self.get(name).map(|record| Saved {
            trigger: record.trigger.clone(),
            added_by: record.added_by.clone(),
            max_mode: record.max_mode,
        })
    }

    /// The mode kept with the trigger `name` ([`Record::max_mode`]).
    pub(super) fn max_mode(&self, name: &str) -> Option<ModeCap> {
        self.get(name).ok()?.max_mode
    }

    /// Refuses once the trigger of `allowed`'s name is another than that.
    pub(super) fn is_still(&self, allowed: &Saved) -> Result<(), Refused> {
        let name = &allowed.trigger.name;
        match self.get(name)?.is_still(allowed) {
            true => Ok(()),
            false => Err(Refused::Changed(name.clone())),
        }
    }

    /// Refuses an agent a trigger woke, until a person speaks.
    fn may_change(&self, by: By<'_>) -> Result<(), Refused> {
        match by {
            By::Agent(session) if self.triggered.contains(session) => Err(Refused::Triggered),
            By::Agent(_) | By::Person => Ok(()),
        }
    }

    /// Whether `by` may save `trigger`; and whether its check, if it has
    /// one, is new and runs first.
    pub(super) fn admit(&self, trigger: &Trigger, by: By<'_>) -> Result<bool, Refused> {
        parse(trigger)?;
        permit_limit(by, trigger)?;
        self.may_change(by)?;
        let Ok(old) = self.get(&trigger.name) else {
            admit_trigger(self.triggers.len())?;
            return Ok(trigger.check.is_some());
        };
        if by != By::Person && old.trigger.target != trigger.target {
            return Err(Refused::Elsewhere {
                name: trigger.name.clone(),
                elsewhere: runs_at(&old.trigger.target),
            });
        }
        Ok(trigger.check.is_some() && !old.checks_as(trigger))
    }

    /// Adds `trigger`, or replaces the one of its name, whose check runs in
    /// `folder` and `printed` that when it ran just now, for the agent with
    /// the rights `adder`, or for a person.
    pub(super) fn save(
        &mut self,
        trigger: Trigger,
        folder: PathBuf,
        adder: Option<&Rights>,
        printed: Option<&str>,
        now: u64,
    ) -> Result<(), Refused> {
        let by = adder.map_or(By::Person, |adder| By::Agent(&adder.session));
        self.admit(&trigger, by)?;
        if let Some(TriggerTime::Once { at: Some(at), .. }) = trigger.when {
            let seconds = i64::try_from(at).map_err(|_| Refused::Once)?;
            if at <= now || chrono::DateTime::from_timestamp(seconds, 0).is_none() {
                return Err(Refused::Once);
            }
        }
        let same = |record: &Record| record.trigger.name == trigger.name;
        let old = self.triggers.iter().position(same);
        let old = old.map(|at| self.triggers.remove(at));
        let mut record = Record::new(trigger, folder, adder, now);
        if let Some(old) = old {
            record.replace(old, now);
        }
        if let Some(printed) = printed {
            if record.once.is_none() {
                record.seen = Seen::all(printed);
            } else if !printed.trim().is_empty() {
                record.wait_with(printed, /*due*/ None, now);
            }
        }
        self.triggers.push(record);
        self.triggers
            .sort_by(|a, b| a.trigger.name.cmp(&b.trigger.name));
        Ok(())
    }

    pub(super) fn remove(&mut self, name: &str) -> Result<(), Refused> {
        self.get(name)?;
        self.triggers.retain(|record| record.trigger.name != name);
        Ok(())
    }

    pub(super) fn pause(
        &mut self,
        name: &str,
        paused: bool,
        by: By<'_>,
        now: u64,
    ) -> Result<(), Refused> {
        if !paused {
            self.may_change(by)?;
        }
        let record = self.get_mut(name)?;
        // Time that passed while it was paused is not missed.
        if record.trigger.paused && !paused && record.once.is_none() {
            record.since = Since::new(now);
            record.checking = record.checking.map(|_| record.since);
        }
        record.trigger.paused = paused;
        Ok(())
    }

    /// Starts the run that is due at `now`, one each [`START_GAP`]. One that
    /// now waits is to be saved. Also says when to look next.
    pub(super) fn look<Z: TimeZone>(&mut self, now: u64, zone: &Z) -> (Option<Step>, Option<u64>) {
        let (mut step, mut next) = (None, None::<u64>);
        let mut sooner = |at: u64| next = Some(next.map_or(at, |next| next.min(at)));
        for record in &mut self.triggers {
            let Some(schedule) = record.schedule() else {
                continue;
            };
            // The clock of one whose check still runs stands meanwhile, so
            // the time it is due next is not lost.
            if record.checking.is_some() {
                continue;
            }
            // Tried again after that, though its next time is far off.
            if let Some(until) = record.waits_until(now) {
                sooner(until);
                continue;
            }
            if let Some(until) = record.next_try(now) {
                sooner(until);
            }
            let mut since = record.since;
            let due = match since.look(schedule, now, zone) {
                Look::At(at) => {
                    record.since = since;
                    sooner(at);
                    if !record.may_retry(now) {
                        continue;
                    }
                    None
                }
                Look::Due(due) => Some(due),
            };
            // Of a clock set back meanwhile, nothing but the gap counts.
            let gone = self.started.map_or(START_GAP, |at| at.abs_diff(now));
            if gone < START_GAP {
                sooner(now + START_GAP - gone);
                continue;
            }
            if let Err(refused) = record.admit(now) {
                sooner(match refused {
                    // Its one time stays due.
                    Refused::Limit(LimitReached::Runs { until, .. }) if record.once.is_some() => {
                        until
                    }
                    _ => now,
                });
                record.held_back(&refused, now);
                record.since = since;
                continue;
            }
            // Looked at again at once, for when it is due next.
            sooner(now);
            self.started = Some(now);
            // One tried again has its lines already.
            let due = due.filter(|_| !record.has_once_result());
            let check = due.and_then(|due| record.check(Some(due)));
            step = Some(match check {
                Some(check) => {
                    record.checking = Some(since);
                    Step::Check(check)
                }
                None => {
                    record.since = since;
                    match due {
                        Some(_) => record.wait_with("", due, now),
                        None => record.try_again(now),
                    }
                    Step::Waits {
                        name: record.trigger.name.clone(),
                        item: String::new(),
                    }
                }
            });
        }
        (step, next)
    }

    /// A person wants the trigger `name` to run: a session that could not be
    /// opened is tried again at once.
    pub(super) fn end_wait(&mut self, name: &str) {
        let Ok(record) = self.get_mut(name) else {
            return;
        };
        for pending in record
            .lanes
            .iter_mut()
            .filter_map(|lane| lane.pending.as_mut())
        {
            pending.end_wait();
        }
    }

    /// Runs the trigger `name` by hand, with `text` in place of its check.
    ///
    /// # Errors
    ///
    /// Why it can't run, and, with items, why not all of `text` can wait. Drop
    /// the change then.
    pub(super) fn run(
        &mut self,
        name: &str,
        text: Option<&str>,
        max_bytes: usize,
        now: u64,
    ) -> Result<Step, Refused> {
        let record = self.get_mut(name)?;
        record.admit(now)?;
        let has_result = record.has_once_result();
        if has_result
            && !record
                .lanes
                .shared()
                .pending
                .as_ref()
                .is_some_and(Pending::is_held)
        {
            return Err(Refused::AlreadyWaiting);
        }
        // One that is held starts again with the result it has.
        let check = record.check(/*due*/ None).filter(|_| !has_result);
        let text = match (text, check) {
            (None, Some(check)) => return Ok(Step::Check(check)),
            (text, _) if record.trigger.per_item => {
                let item = record.take_text(text.unwrap_or_default(), max_bytes, now)?;
                return Ok(item.map_or(Step::Nothing, |item| Step::Waits {
                    name: name.to_owned(),
                    item,
                }));
            }
            (None, None) => String::new(),
            (Some(text), _) => {
                let waiting = record.lanes.waiting_bytes();
                fitted(text, max_bytes.saturating_sub(waiting))
            }
        };
        record.wait_with(&text, /*due*/ None, now);
        Ok(Step::Waits {
            name: name.to_owned(),
            item: String::new(),
        })
    }

    /// `check` ended. One the clock started moves its trigger's clock, which
    /// alone is not worth saving.
    pub(super) fn check_ended(&mut self, check: &Check) {
        if check.due.is_none() {
            return;
        }
        if let Ok(record) = self.get_mut(&check.name) {
            if record.once == check.once {
                record.since = record.checking.take().unwrap_or(record.since);
            }
        }
    }

    /// `check` ended with `printed`, or failed. What it found new waits for
    /// a session, `max_bytes` of it at most.
    ///
    /// # Errors
    ///
    /// When it failed, its trigger ran as often as it may, or all it found
    /// new has to wait for room.
    pub(super) fn checked(
        &mut self,
        check: &Check,
        printed: Result<String, String>,
        max_bytes: usize,
        now: u64,
    ) -> Result<Checked, Refused> {
        let Ok(record) = self.get_mut(&check.name) else {
            return Ok(Checked::Nothing);
        };
        // Changed or moved meanwhile: this is the output of another check.
        if record.check(check.due).as_ref() != Some(check) || record.has_once_result() {
            return Ok(Checked::Nothing);
        }
        let printed = printed.map_err(|message| {
            record.check_went(Some(message.clone()));
            Refused::Check(message)
        })?;
        record.checked(&printed, check.due, max_bytes, now)
    }

    /// The runs that wait for a session to be opened, or loaded, for them.
    pub(super) fn undelivered(&self) -> Vec<Undelivered> {
        let lanes = |record: &Record| -> Vec<Undelivered> {
            let lanes = record.lanes.iter();
            lanes
                .filter(|lane| lane.pending.as_ref().is_some_and(Pending::is_to_open))
                .filter_map(|lane| {
                    Some(Undelivered {
                        name: record.trigger.name.clone(),
                        item: lane.item.clone(),
                        to: destination(record, lane)?,
                    })
                })
                .collect()
        };
        self.triggers.iter().flat_map(lanes).collect()
    }

    /// The session of `run` is about to be opened, unless the run is another
    /// by now, as its trigger was replaced. Save the book first.
    pub(super) fn opening(&mut self, run: &Undelivered, now: u64) -> Option<Opening> {
        if !self.undelivered().contains(run) {
            return None;
        }
        self.last_opening = Opening(self.last_opening.0 + 1);
        let opening = self.last_opening;
        let record = self.get_mut(&run.name).ok()?;
        record.opening(&run.item, opening, now);
        Some(opening)
    }

    /// What came of `opening`, for the run of `name`, which waits on when
    /// that failed: for its next try, or until someone opens the session.
    /// Whether that run still waited to hear.
    pub(super) fn opened(
        &mut self,
        name: &str,
        opening: Opening,
        opened: Opened,
        now: u64,
    ) -> bool {
        self.get_mut(name)
            .is_ok_and(|record| record.opened(opening, opened, now))
    }

    /// The session of the run of `name`, busy before, is to be opened again.
    pub(super) fn retry(&mut self, name: &str, opening: Opening) {
        let record = self.get_mut(name).ok();
        let lane = record.and_then(|record| record.lanes.waiting_on(opening));
        if let Some(pending) = lane.and_then(|lane| lane.pending.as_mut()) {
            pending.retry();
        }
    }

    /// The sessions that are to take the runs of `name` that wait, of those
    /// there are.
    pub(super) fn destinations(&self, name: &str) -> Vec<SessionId> {
        let Ok(record) = self.get(name) else {
            return Vec::new();
        };
        let waits = |lane: &&Lane| {
            let pending = lane.pending.as_ref();
            // One with an item that heard of its run hears no other's.
            pending.is_some_and(|run| !record.trigger.per_item || run.is_unheard())
        };
        let to = record.lanes.iter().filter(waits);
        let to = to.filter_map(|lane| lane.destination(&record.trigger));
        to.cloned().collect()
    }

    /// The sessions that `name` goes back to at each run: its one, or its
    /// items'.
    pub(super) fn returns_to(&self, name: &str) -> Vec<SessionId> {
        let Ok(record) = self.get(name) else {
            return Vec::new();
        };
        let lanes = record.lanes.iter();
        let to = lanes.filter_map(|lane| lane.destination(&record.trigger));
        to.filter(|session| record.returns_to(session))
            .cloned()
            .collect()
    }

    /// Where the run of `name` for `item` started at `since` is.
    pub(super) fn placed(&self, name: &str, item: &str, since: u64) -> Result<Placed, Refused> {
        let record = match (self.get(name), &self.last_once) {
            (Err(_), Some((once, run))) if once == name && run.at >= since => {
                return Ok(Placed::In(run.session.clone()))
            }
            (record, _) => record?,
        };
        let changed = || Placed::NotOpened("the trigger changed before it ran".into());
        let Some(lane) = record.lanes.get(item) else {
            return Ok(changed());
        };
        let last = lane.last_run.as_ref();
        if let Some(message) = lane.not_opened() {
            return Ok(Placed::NotOpened(message));
        }
        let taken = last.filter(|run| run.at >= since && lane.pending.is_none());
        if lane.pending.is_none() && taken.is_none() {
            return Ok(changed());
        }
        let session = lane
            .destination(&record.trigger)
            .or(taken.map(|run| &run.session));
        Ok(match session {
            Some(session) if lane.pending.as_ref().is_some_and(Pending::is_unheard) => {
                Placed::Unheard(session.clone())
            }
            Some(session) => Placed::In(session.clone()),
            None => Placed::Nowhere {
                last: last.map(|run| run.session.clone()),
            },
        })
    }

    /// Whether the run of `name` for `item` waits for its session.
    pub(super) fn waits(&self, name: &str, item: &str) -> bool {
        let lane = self
            .get(name)
            .ok()
            .and_then(|record| record.lanes.get(item));
        lane.is_some_and(Lane::waits)
    }

    /// Whether a run waits for `session` to take it.
    pub(super) fn waits_for(&self, session: &SessionId) -> bool {
        self.triggers.iter().any(|record| record.waits_for(session))
    }

    /// Whether the trigger `name` is `session`'s too
    /// ([`Record::belongs_to`]).
    pub(super) fn belongs_to(&self, name: &str, session: &SessionId) -> bool {
        self.get(name)
            .is_ok_and(|record| record.belongs_to(session))
    }

    /// Whether a trigger's next run may go to `session`
    /// ([`Record::returns_to`]).
    pub(super) fn may_go_to(&self, session: &SessionId) -> bool {
        self.triggers
            .iter()
            .any(|record| record.returns_to(session))
    }

    /// [`Self::may_go_to`], on a schedule, with no one there.
    pub(super) fn wakes(&self, session: &SessionId) -> bool {
        self.triggers
            .iter()
            .any(|record| record.returns_to(session) && record.schedule().is_some())
    }

    /// The runs that wait for `session`, for a turn of it to read. From here
    /// on its agent adds and changes no trigger, until a person speaks. Save
    /// the book before the turn reads them.
    pub(super) fn take(&mut self, session: &SessionId, now: u64) -> Vec<Run> {
        let runs: Vec<Run> = self
            .triggers
            .iter_mut()
            .filter_map(|record| record.take(session, now))
            .collect();
        if !runs.is_empty() {
            self.triggered.insert(session.clone());
        }
        runs
    }

    /// A turn of `session` read `runs`. A one-time trigger ends with its run.
    pub(super) fn taken(&mut self, session: &SessionId, runs: &[Run]) {
        for run in runs {
            let Ok(record) = self.get_mut(&run.name) else {
                continue;
            };
            // Another trigger by now, if either is a one-time one.
            if record.once != run.once {
                continue;
            }
            let last = LastRun {
                at: run.at,
                due: run.due,
                session: session.clone(),
                turn: RunTurn::UnderWay,
            };
            if run.once.is_some() {
                self.triggers.retain(|record| record.once != run.once);
                self.last_once = Some((run.name.clone(), last));
                continue;
            }
            record.taken(&run.item, last);
        }
    }

    /// Whether the turn of `session` under way read a run.
    pub(super) fn is_read_in(&self, session: &SessionId) -> bool {
        self.triggers
            .iter()
            .flat_map(|record| record.lanes.iter())
            .flat_map(Lane::read_runs)
            .any(|run| run.is_under_way_in(session))
    }

    /// The turn of `session` under way ended so.
    pub(super) fn turn_ended(&mut self, session: &SessionId, turn: &RunTurn) {
        for lane in self.lanes_mut() {
            lane.turn_ended(session, turn);
        }
    }

    /// Rho continues `turn`, which its stop cut off.
    pub(super) fn continued(&mut self, turn: &TurnId) {
        for lane in self.lanes_mut() {
            lane.continued(turn);
        }
    }

    fn lanes_mut(&mut self) -> impl Iterator<Item = &mut Lane> {
        let records = self.triggers.iter_mut();
        records.flat_map(|record| record.lanes.iter_mut())
    }

    /// No turn read `runs`: they wait again.
    pub(super) fn give_back(&mut self, runs: &[Run]) {
        for run in runs {
            let Ok(record) = self.get_mut(&run.name) else {
                continue;
            };
            if record.once != run.once {
                continue;
            }
            let lane = record.lanes.get_mut(&run.item);
            if let Some(pending) = lane.and_then(|lane| lane.pending.as_mut()) {
                pending.give_back();
            }
        }
    }

    /// `by` sent `session` a message: a person's ends what a trigger's run
    /// began there, and an agent's brings along what one brought its own.
    pub(super) fn spoke(&mut self, by: By<'_>, session: &SessionId) {
        match by {
            By::Person => {
                self.triggered.remove(session);
            }
            By::Agent(from) if self.triggered.contains(from) => {
                self.triggered.insert(session.clone());
            }
            By::Agent(_) => {}
        }
    }

    /// Whether what `session` does goes back to a trigger's run.
    pub(super) fn is_triggered(&self, session: &SessionId) -> bool {
        self.triggered.contains(session)
    }

    /// `session` reads what goes back to a trigger's run.
    pub(super) fn reads_triggered(&mut self, session: &SessionId) {
        self.triggered.insert(session.clone());
    }

    /// The triggers the agent of `session` added end. Unlike in
    /// [`Self::forget`], the session is still there, and so is what a person
    /// has run in it.
    pub(super) fn end_added_by(&mut self, session: &SessionId) {
        self.triggers
            .retain(|record| record.added_by.as_ref() != Some(session));
    }

    /// `session` was deleted: the triggers that run in it, and those its
    /// agent added, go with it.
    pub(super) fn forget(&mut self, session: &SessionId, now: u64) {
        self.triggers
            .retain(|record| !record.targets(session) && record.added_by.as_ref() != Some(session));
        for record in &mut self.triggers {
            record.forget(session, now);
        }
        self.triggered.remove(session);
    }

    /// Whether something is to be told of a trigger. Save the book before
    /// [`Self::take_held`].
    pub(super) fn has_held(&self) -> bool {
        self.triggers
            .iter()
            .any(|record| !record.to_tell.is_empty())
    }

    /// What keeps triggers from running and was not told yet.
    pub(super) fn take_held(&mut self) -> Vec<HeldTrigger> {
        self.triggers
            .iter_mut()
            .flat_map(Record::take_held)
            .collect()
    }

    /// Every session a trigger names.
    pub(super) fn sessions(&self) -> BTreeSet<SessionId> {
        self.triggers
            .iter()
            .flat_map(|record| {
                let runs_in = match &record.trigger.target {
                    TriggerTarget::Session { session } => Some(session),
                    _ => None,
                };
                let read = record.lanes.iter().flat_map(Lane::read_runs);
                let read = read.map(|run| &run.session);
                read.chain(runs_in).chain(&record.added_by)
            })
            .chain(&self.triggered)
            .cloned()
            .collect()
    }

    /// The triggers as clients see them at `now`, each run's session as
    /// `state` says it stands.
    pub(super) fn listed<Z: TimeZone>(
        &self,
        now: u64,
        zone: &Z,
        state: impl Fn(&SessionId) -> Option<JobState>,
    ) -> TriggerList {
        TriggerList::new(
            self.triggers
                .iter()
                .map(|record| record.listed(now, zone, &state))
                .collect(),
        )
    }
}

/// Where the pending run of `lane` goes, unless this Rho doesn't know.
fn destination(record: &Record, lane: &Lane) -> Option<Destination> {
    if let Some(session) = lane.destination(&record.trigger) {
        return Some(Destination::Session(session.clone()));
    }
    let TriggerTarget::Workspace { path } = &record.trigger.target else {
        return None;
    };
    Some(Destination::New {
        session: NewSession {
            folder: path.clone(),
            agent: record.trigger.agent.clone(),
            permission_mode: record.trigger.permission_mode,
            parent: record.added_by.clone(),
            max_mode: record.max_mode,
        },
        last: lane.last_run.as_ref().map(|run| run.session.clone()),
    })
}

#[cfg(test)]
#[path = "book_tests.rs"]
mod tests;
