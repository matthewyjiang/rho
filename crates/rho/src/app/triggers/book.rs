//! Every trigger and where it stands, without the clock, the disk or the
//! sessions: [`super::Triggers`] hands it what those say, and saves it when
//! a change says so.

use std::{collections::BTreeSet, path::PathBuf};

use chrono::TimeZone;
use rho_protocol::{
    JobState, PermissionMode, SessionId, Trigger, TriggerList, TriggerTarget, TriggerTime, TurnId,
};
use serde::{Deserialize, Serialize};

use crate::caller_context::ModeCap;

use super::{
    due::{Look, Since},
    limits::{admit_trigger, SHORTEST_EVERY, TRIGGERS},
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
}

/// What running a trigger takes next.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Step {
    /// Its check, whose output goes to [`Book::checked`].
    Check(Check),
    /// Nothing: the run of the trigger of this name waits for a session.
    Waits(String),
}

/// What [`Book::checked`] made of a check's output.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Checked {
    /// New lines wait for a session.
    Waits,
    Nothing,
}

/// A run that waits for a session to be opened, or loaded, to take it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Undelivered {
    pub(crate) name: String,
    pub(crate) to: Destination,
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

#[derive(Default)]
pub(crate) struct Activity {
    pub(crate) active: BTreeSet<SessionId>,
    pub(crate) uncertain: BTreeSet<SessionId>,
    pub(crate) messages: Vec<(u64, SessionId, Option<SessionId>)>,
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

    /// While an older writer refuses v2, it cannot record who forwarded
    /// work. Only ambiguous participants overlapping an active restricted
    /// source inherit the restriction without a positive sender record.
    pub(super) fn recover(&mut self, mut activity: Activity) {
        if !self.triggered.is_disjoint(&activity.active) {
            self.triggered.extend(activity.uncertain);
        }
        activity.messages.sort_by_key(|event| event.0);
        for group in activity.messages.chunk_by(|a, b| a.0 == b.0) {
            // Session rows have second precision. Resolve links within a
            // second independently of the order the jobs were enumerated.
            loop {
                let before = self.triggered.len();
                for (_, session, sender) in group {
                    if let Some(from) = sender {
                        self.spoke(By::Agent(from), session);
                    }
                }
                if before == self.triggered.len() {
                    break;
                }
            }
            // Keep all senders fixed while replaying each recipient's own
            // transcript. A person can clear only the session they wrote in.
            let mut cleared = BTreeSet::new();
            for (_, session, sender) in group {
                match sender {
                    None => {
                        cleared.insert(session);
                    }
                    Some(from) if self.triggered.contains(from) => {
                        cleared.remove(session);
                    }
                    Some(_) => {}
                }
            }
            for session in cleared {
                self.spoke(By::Person, session);
            }
        }
    }

    pub(super) fn has_claim(&self, session: &SessionId) -> bool {
        self.triggers
            .iter()
            .any(|record| record.claimed.as_ref() == Some(session))
    }

    pub(super) fn has_restricted_sessions(&self) -> bool {
        !self.triggered.is_empty()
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
                record.wait_with(printed.to_owned(), /*due*/ None, now);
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
            // Looked at again at once, for when it is due next.
            sooner(now);
            if let Err(refused) = record.admit(now) {
                record.held_back(&refused, now);
                record.since = since;
                continue;
            }
            self.started = Some(now);
            // One tried again has its lines already.
            let due = due.filter(|_| record.once.is_none() || record.pending.is_none());
            let check = due.and_then(|due| record.check(Some(due)));
            step = Some(match check {
                Some(check) => {
                    record.checking = Some(since);
                    Step::Check(check)
                }
                None => {
                    record.since = since;
                    match due {
                        Some(_) => record.wait_with(String::new(), due, now),
                        None => record.try_again(now),
                    }
                    Step::Waits(record.trigger.name.clone())
                }
            });
        }
        (step, next)
    }

    /// A person wants the trigger `name` to run: a session that could not be
    /// opened is tried again at once.
    pub(super) fn end_wait(&mut self, name: &str) {
        if let Some(pending) = self.pending_mut(name) {
            pending.end_wait();
        }
    }

    /// Runs the trigger `name` by hand, with `text` in place of its check.
    pub(super) fn run(
        &mut self,
        name: &str,
        text: Option<&str>,
        max_bytes: usize,
        now: u64,
    ) -> Result<Step, Refused> {
        let record = self.get_mut(name)?;
        record.admit(now)?;
        if record.once.is_some() && record.pending.is_some() {
            return Err(Refused::AlreadyWaiting);
        }
        let text = match (text, record.check(/*due*/ None)) {
            (None, Some(check)) => return Ok(Step::Check(check)),
            (None, None) => String::new(),
            (Some(text), _) => {
                let waiting = record.pending.as_ref().map_or(0, |run| run.text.len());
                fitted(text, max_bytes.saturating_sub(waiting))
            }
        };
        record.wait_with(text, /*due*/ None, now);
        Ok(Step::Waits(name.to_owned()))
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

    pub(super) fn check_not_saved(&mut self, check: &Check, error: &Refused) {
        self.check_ended(check);
        if let Ok(record) = self.get_mut(&check.name) {
            if record.once == check.once && record.pending.is_none() {
                record.check_went(Some(error.to_string()));
            }
        }
    }

    /// `check` ended with `printed`, or failed. What it found new waits for
    /// a session, `max_bytes` of it at most.
    ///
    /// # Errors
    ///
    /// When it failed, or its trigger ran as often as it may.
    pub(super) fn checked(
        &mut self,
        check: &Check,
        printed: Result<String, String>,
        max_bytes: usize,
        now: u64,
    ) -> Result<Checked, Refused> {
        let record = self.get_mut(&check.name)?;
        // Changed or moved meanwhile: this is the output of another check.
        if record.check(check.due).as_ref() != Some(check)
            || (record.once.is_some() && record.pending.is_some())
        {
            return Ok(Checked::Nothing);
        }
        let printed = printed.map_err(|message| {
            record.check_went(Some(message.clone()));
            Refused::Check(message)
        })?;
        record.check_went(/*failed*/ None);
        // Before the lines count as seen, which a run refused must not do.
        let waits_for_next_try = record.waits_until(now).is_some();
        if !waits_for_next_try {
            if let Err(refused) = record.admit(now) {
                // Who runs it by hand reads that in the answer.
                if check.due.is_some() {
                    record.held_back(&refused, now);
                }
                return Err(refused);
            }
        }
        if record.once.is_some() {
            if printed.trim().is_empty() {
                return Ok(Checked::Nothing);
            }
            record.wait_with(fitted(&printed, max_bytes), check.due, now);
            return Ok(Checked::Waits);
        }
        let waiting = record.pending.as_ref().map_or("", |run| run.text.as_str());
        let new = record.seen.take_new(&printed, waiting, max_bytes);
        // Its session failed to open while the check ran. The next try brings
        // these lines too, and comes no sooner for them.
        if let Some(pending) = record.pending.as_mut().filter(|_| waits_for_next_try) {
            pending.add(&new, check.due);
            return Ok(Checked::Waits);
        }
        // With nothing new, a run no session has read yet is tried again, but
        // not one given up, whose text is gone.
        let still_waits = record.pending.as_ref().is_some_and(Pending::waits);
        if new.is_empty() && !still_waits {
            return Ok(Checked::Nothing);
        }
        record.wait_with(new, check.due, now);
        Ok(Checked::Waits)
    }

    /// The runs that wait for a session to be opened, or loaded, for them.
    pub(super) fn undelivered(&self) -> Vec<Undelivered> {
        self.triggers
            .iter()
            .filter(|record| {
                record.claimed.is_none() && record.pending.as_ref().is_some_and(Pending::is_to_open)
            })
            .filter_map(|record| {
                let to = match (&record.trigger.target, record.destination()) {
                    (_, Some(session)) => Destination::Session(session.clone()),
                    (TriggerTarget::Workspace { path }, None) => Destination::New {
                        session: NewSession {
                            folder: path.clone(),
                            agent: record.trigger.agent.clone(),
                            permission_mode: record.trigger.permission_mode,
                            parent: record.added_by.clone(),
                            max_mode: record.max_mode,
                        },
                        last: record.last_run.as_ref().map(|run| run.session.clone()),
                    },
                    _ => return None,
                };
                Some(Undelivered {
                    name: record.trigger.name.clone(),
                    to,
                })
            })
            .collect()
    }

    fn pending_mut(&mut self, name: &str) -> Option<&mut Pending> {
        self.get_mut(name).ok()?.pending.as_mut()
    }

    /// The session of `run` is about to be opened, unless the run is another
    /// by now, as its trigger was replaced. Save the book first.
    pub(super) fn opening(&mut self, run: &Undelivered, now: u64) -> Option<Opening> {
        if !self.undelivered().contains(run) {
            return None;
        }
        self.last_opening = Opening(self.last_opening.0 + 1);
        let opening = self.last_opening;
        self.get_mut(&run.name).ok()?.opening(opening, now);
        Some(opening)
    }

    /// The trigger `name`, while its run waits for what comes of `opening`.
    fn waits_on(&mut self, name: &str, opening: Opening) -> Option<&mut Record> {
        let record = self.get_mut(name).ok()?;
        let of_run = record.pending.as_ref()?.opening;
        (of_run == Some(opening)).then_some(record)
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
        let record = self.waits_on(name, opening);
        record.map(|record| record.opened(opened, now)).is_some()
    }

    /// The session of the run of `name`, busy before, is to be opened again.
    pub(super) fn retry(&mut self, name: &str, opening: Opening) {
        let record = self.waits_on(name, opening);
        if let Some(pending) = record.and_then(|record| record.pending.as_mut()) {
            pending.retry();
        }
    }

    /// The session that is to take the run of `name`, once there is one.
    pub(super) fn destination(&self, name: &str) -> Option<&SessionId> {
        self.get(name).ok()?.destination()
    }

    /// Where the run of `name` started at `since` is.
    pub(super) fn placed(&self, name: &str, since: u64) -> Result<Placed, Refused> {
        let record = self.get(name)?;
        let last = record.last_run.as_ref();
        if let Some(message) = record.pending.as_ref().and_then(Pending::not_opened) {
            return Ok(Placed::NotOpened(message));
        }
        let taken = last.filter(|run| run.at >= since && record.pending.is_none());
        if record.pending.is_none() && taken.is_none() {
            return Ok(Placed::NotOpened(
                "the trigger changed before it ran".into(),
            ));
        }
        let session = record.destination().or(taken.map(|run| &run.session));
        Ok(match session {
            Some(session) if record.pending.as_ref().is_some_and(Pending::is_unheard) => {
                Placed::Unheard(session.clone())
            }
            Some(session) => Placed::In(session.clone()),
            None => Placed::Nowhere {
                last: last.map(|run| run.session.clone()),
            },
        })
    }

    /// Whether the run of `name` waits for its session.
    pub(super) fn waits(&self, name: &str) -> bool {
        self.get(name)
            .is_ok_and(|record| record.pending.as_ref().is_some_and(Pending::waits))
    }

    /// Whether a run waits for `session` to take it.
    pub(super) fn waits_for(&self, session: &SessionId) -> bool {
        self.triggers.iter().any(|record| {
            record.claimed.is_none()
                && record.destination() == Some(session)
                && record.pending.as_ref().is_some_and(Pending::waits)
        })
    }

    /// Whether the trigger `name` is `session`'s too
    /// ([`Record::belongs_to`]).
    pub(super) fn belongs_to(&self, name: &str, session: &SessionId) -> bool {
        self.get(name)
            .is_ok_and(|record| record.belongs_to(session))
    }

    /// Whether a trigger sends to `session` each time it runs.
    pub(super) fn targets(&self, session: &SessionId) -> bool {
        self.triggers.iter().any(|record| record.targets(session))
    }

    /// Whether a trigger sends to `session` on a schedule, with no one there.
    pub(super) fn wakes(&self, session: &SessionId) -> bool {
        self.triggers
            .iter()
            .any(|record| record.targets(session) && record.schedule().is_some())
    }

    /// The runs that wait for `session`, for a turn of it to read. From here
    /// on its agent adds and changes no trigger, until a person speaks. Save
    /// the book before the turn reads them.
    pub(super) fn take(&mut self, session: &SessionId, now: u64) -> Vec<Run> {
        let runs: Vec<Run> = self
            .triggers
            .iter_mut()
            .filter(|record| record.claimed.is_none() && record.destination() == Some(session))
            .filter_map(|record| {
                let run = record.take(now)?;
                if run.once.is_some() {
                    record.claimed = Some(session.clone());
                }
                Some(run)
            })
            .collect();
        if !runs.is_empty() {
            self.triggered.insert(session.clone());
        }
        runs
    }

    /// A session checkpoint contains these receipts, not necessarily for
    /// the schedules that now have the same names.
    pub(super) fn retire(&mut self, session: &SessionId, ids: &[&str]) {
        self.triggers.retain(|record| {
            record.claimed.as_ref() != Some(session)
                || record.once.as_deref().is_none_or(|id| !ids.contains(&id))
        });
    }

    /// A turn of `session` read `runs`.
    pub(super) fn taken(&mut self, session: &SessionId, runs: &[Run]) {
        for run in runs {
            let Ok(record) = self.get_mut(&run.name) else {
                continue;
            };
            if run.once.is_some() || record.once.is_some() {
                continue;
            }
            record.pending = record.pending.take().and_then(Pending::read);
            record.taken(LastRun {
                at: run.at,
                due: run.due,
                session: session.clone(),
                turn: RunTurn::UnderWay,
            });
        }
    }

    /// Whether the turn of `session` under way read a run.
    pub(super) fn is_read_in(&self, session: &SessionId) -> bool {
        self.triggers
            .iter()
            .flat_map(Record::read_runs)
            .any(|run| run.is_under_way_in(session))
    }

    /// The turn of `session` under way ended so.
    pub(super) fn turn_ended(&mut self, session: &SessionId, turn: &RunTurn) {
        for record in &mut self.triggers {
            record.turn_ended(session, turn);
        }
    }

    /// Rho continues `turn`, which its stop cut off.
    pub(super) fn continued(&mut self, turn: &TurnId) {
        for record in &mut self.triggers {
            record.continued(turn);
        }
    }

    /// No turn read `runs`: they wait again.
    pub(super) fn give_back(&mut self, runs: &[Run]) {
        for run in runs {
            let Ok(record) = self.get_mut(&run.name) else {
                continue;
            };
            // A dropped delivery may already have reached the model. Without
            // a session receipt leave its claim held rather than replay it.
            if run.once.is_some() || record.once.is_some() {
                continue;
            }
            if let Some(pending) = &mut record.pending {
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
                let last = record.last_run.as_ref().map(|run| &run.session);
                let failed = record.last_failure.as_ref().map(|run| &run.session);
                [runs_in, record.added_by.as_ref(), last, failed]
            })
            .flatten()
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

#[cfg(test)]
#[path = "book_tests.rs"]
mod tests;
