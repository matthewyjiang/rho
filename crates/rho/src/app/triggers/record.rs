//! One trigger as it was set, and where it stands.

use std::path::PathBuf;

use chrono::{NaiveTime, TimeZone};
use rho_protocol::{
    JobState, ListedTrigger, SessionId, Trigger, TriggerFailure, TriggerHold, TriggerRun,
    TriggerTarget, TriggerTime, TurnId,
};
use serde::{Deserialize, Deserializer, Serialize};

use crate::{app::session_control::Refusal, caller_context::ModeCap, permission::PermissionMode};

use super::{
    due::{Look, Schedule, Since},
    limits::{runs_a_day, LimitReached, RecentRuns, DAY, MAY_RUN_A_DAY, SHORTEST_EVERY},
    rights::Rights,
    run::{LastRun, Opened, Opening, Pending, Run, RunTurn, LATE},
    seen::Seen,
    told::{Problem, Told},
};

/// The longest name, which every list shows whole.
const NAME_CHARS: usize = 40;

/// Why a trigger isn't added, changed or run.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum Refused {
    #[error("a trigger's name is one line of 1 to {NAME_CHARS} characters")]
    Name,
    #[error("a trigger needs a prompt")]
    NoPrompt,
    #[error("a trigger runs at most once a minute")]
    TooOften,
    #[error("a trigger's daily limit is from {} to {} runs", MAY_RUN_A_DAY.start(), MAY_RUN_A_DAY.end())]
    DailyLimit,
    #[error("only a person can set a trigger's daily limit")]
    PersonSetsLimit,
    #[error("only a trigger with new sessions takes an agent or a permission mode; session {} keeps its own", .0.as_str())]
    KeepsItsOwn(SessionId),
    #[error("this session is in {}, so its trigger can't open sessions in {}", .session.label(), .asked.label())]
    LooserMode {
        session: PermissionMode,
        asked: PermissionMode,
    },
    #[error("this Rho does not know that permission mode")]
    UnknownMode,
    /// The agent of its new sessions can't be found, and why.
    #[error("{0}")]
    Agent(String),
    #[error("a time of day is written as 09:00, not `{0}`")]
    TimeOfDay(String),
    #[error("this Rho does not know that kind of trigger")]
    UnknownKind,
    #[error("once needs a future timestamp, or a check and interval, and no daily limit")]
    Once,
    #[error("this one-time trigger already has a result waiting for delivery")]
    AlreadyWaiting,
    #[error("no trigger is named `{0}`")]
    NotFound(String),
    /// Another trigger than the one a person allowed.
    #[error("trigger `{0}` changed since that was allowed; ask again")]
    Changed(String),
    #[error("trigger `{name}` runs {elsewhere}; pick another name")]
    Elsewhere { name: String, elsewhere: String },
    #[error(
        "a trigger started this work, so it can't add or change one until a person writes here"
    )]
    Triggered,
    /// A session no job of the daemon's is of, as one of another Rho's.
    #[error("this Rho runs no session {}, whose agent asks", .0.as_str())]
    UnknownSession(SessionId),
    #[error("this session's rights over others are limited, so its triggers run in it or in new sessions")]
    OwnSessionOnly,
    #[error(transparent)]
    Rights(#[from] Refusal),
    #[error("{0}")]
    Session(String),
    #[error("the check failed: {0}")]
    Check(String),
    #[error(transparent)]
    Limit(#[from] LimitReached),
    #[error("its session could not be opened; it may be tried again in {}", humantime::format_duration(std::time::Duration::from_secs(*seconds)))]
    TriedLater { seconds: u64 },
    /// The state file, and why it can't be read.
    #[error("{0}")]
    Unreadable(String),
    #[error("could not save the triggers: {0}")]
    NotSaved(String),
}

/// Who adds, changes or runs a trigger.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum By<'a> {
    Person,
    /// The agent of this session.
    Agent(&'a SessionId),
}

impl<'a> By<'a> {
    /// The session whose agent it is; `None` for a person.
    pub(super) fn agent(self) -> Option<&'a SessionId> {
        match self {
            Self::Person => None,
            Self::Agent(session) => Some(session),
        }
    }
}

/// A trigger as it was set, and by whom: what a person allows a run of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Saved {
    pub(crate) trigger: Trigger,
    /// The session whose agent added it; `None` for a person's.
    pub(crate) added_by: Option<SessionId>,
    /// [`Record::max_mode`].
    pub(super) max_mode: Option<ModeCap>,
}

/// One trigger as the state file holds it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Record {
    pub(super) trigger: Trigger,
    /// One identity for the schedule, its winning result and the receipt in the session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) once: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) claimed: Option<SessionId>,
    /// Where its check runs: its session's folder, or the one its new
    /// sessions open in.
    pub(super) folder: PathBuf,
    /// The session whose agent added it; `None` for a person's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) added_by: Option<SessionId>,
    /// The mode that session was in then, and the most permissive one of the
    /// new sessions its runs open; `None` for a person's, which has no such
    /// limit, and for one an agent added before Rho kept this.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "known_or_strictest"
    )]
    pub(super) max_mode: Option<ModeCap>,
    pub(super) since: Since,
    pub(super) seen: Seen,
    pub(super) runs: RecentRuns,
    /// The run no turn has read yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) pending: Option<Pending>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) last_run: Option<LastRun>,
    /// The last run before that one whose turn did not finish. It takes the
    /// place of the one before it for good, also when Rho then continues it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) last_failure: Option<LastRun>,
    /// While the check the clock started runs: where its clock stands once
    /// that ends. Until then it is due, should Rho stop.
    #[serde(skip)]
    pub(super) checking: Option<Since>,
    /// Why its last check failed, if it did.
    #[serde(skip)]
    pub(super) check_failed: Option<String>,
    #[serde(default, skip_serializing_if = "Told::is_empty")]
    told: Told,
    /// What [`Self::told`] has as told and no hook heard yet. Rho's stop
    /// loses it: better than telling it again at each start.
    #[serde(skip)]
    pub(super) to_tell: Vec<TriggerHold>,
}

/// A trigger and what keeps it from running, for the user's hooks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct HeldTrigger {
    pub(crate) name: String,
    pub(crate) target: TriggerTarget,
    pub(crate) held: TriggerHold,
}

/// A saved mode; the strictest for one that a newer Rho saved and this one
/// doesn't know, which must not cost every trigger.
fn known_or_strictest<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<ModeCap>, D::Error> {
    let mode = Option::<String>::deserialize(deserializer)?;
    Ok(mode.map(|mode| ModeCap::try_from(mode).unwrap_or(ModeCap::STRICTEST)))
}

/// A check to run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Check {
    pub(super) once: Option<String>,
    pub(super) name: String,
    pub(super) command: String,
    pub(super) folder: PathBuf,
    /// When it was due; `None` for one started by hand.
    pub(super) due: Option<u64>,
    /// The session whose agent added its trigger, whose command it is.
    pub(super) added_by: Option<SessionId>,
}

/// `trigger`'s schedule, once everything about it holds.
pub(super) fn parse(trigger: &Trigger) -> Result<Option<Schedule>, Refused> {
    let name = &trigger.name;
    let length = name.chars().count();
    if !(1..=NAME_CHARS).contains(&length) || name.trim() != name || name.contains(char::is_control)
    {
        return Err(Refused::Name);
    }
    if trigger.prompt.trim().is_empty() {
        return Err(Refused::NoPrompt);
    }
    match &trigger.target {
        TriggerTarget::Session { session }
            if trigger.agent.is_some() || trigger.permission_mode.is_some() =>
        {
            return Err(Refused::KeepsItsOwn(session.clone()));
        }
        TriggerTarget::Session { .. } | TriggerTarget::Workspace { .. } => {}
        _ => return Err(Refused::UnknownKind),
    }
    if let Some(mode) = trigger.permission_mode {
        PermissionMode::try_from(mode).map_err(|_| Refused::UnknownMode)?;
    }
    if !MAY_RUN_A_DAY.contains(&runs_a_day(trigger)) {
        return Err(Refused::DailyLimit);
    }
    if matches!(trigger.when, Some(TriggerTime::Once { every_seconds, .. })
        if trigger.daily_limit.is_some() || trigger.check.is_some() != every_seconds.is_some())
    {
        return Err(Refused::Once);
    }
    schedule(trigger.when.as_ref())
}

fn schedule(when: Option<&TriggerTime>) -> Result<Option<Schedule>, Refused> {
    Ok(match when {
        None => None,
        Some(TriggerTime::Every { seconds }) if *seconds < SHORTEST_EVERY => {
            return Err(Refused::TooOften)
        }
        Some(TriggerTime::Every { seconds }) => {
            Some(Schedule::Every(std::time::Duration::from_secs(*seconds)))
        }
        Some(TriggerTime::Once { at, every_seconds }) => {
            if every_seconds.is_some_and(|seconds| seconds < SHORTEST_EVERY) {
                return Err(Refused::TooOften);
            }
            match at {
                Some(at) => Some(Schedule::Once {
                    at: *at,
                    every: every_seconds.map(std::time::Duration::from_secs),
                }),
                None => Some(Schedule::Every(std::time::Duration::from_secs(
                    every_seconds.ok_or(Refused::Once)?,
                ))),
            }
        }
        Some(TriggerTime::Daily { at }) => NaiveTime::parse_from_str(at, "%H:%M")
            .map(|at| Some(Schedule::Daily(at)))
            .map_err(|_| Refused::TimeOfDay(at.clone()))?,
        Some(_) => return Err(Refused::UnknownKind),
    })
}

/// Where a trigger that runs at `target` does, in words.
pub(super) fn runs_at(target: &TriggerTarget) -> String {
    match target {
        TriggerTarget::Session { session } => format!("in session {}", session.as_str()),
        TriggerTarget::Workspace { path } => format!("in new sessions in {}", path.display()),
        _ => "elsewhere".to_owned(),
    }
}

impl Record {
    /// `trigger`, which nobody ran yet, with its check to run in `folder`,
    /// added by the agent with the rights `adder`, or by a person.
    pub(super) fn new(trigger: Trigger, folder: PathBuf, adder: Option<&Rights>, now: u64) -> Self {
        Self {
            once: matches!(trigger.when, Some(TriggerTime::Once { .. }))
                .then(|| uuid::Uuid::new_v4().to_string()),
            claimed: None,
            trigger,
            folder,
            added_by: adder.map(|adder| adder.session.clone()),
            max_mode: adder.map(|adder| adder.mode),
            since: Since::new(now),
            seen: Seen::default(),
            runs: RecentRuns::default(),
            pending: None,
            last_run: None,
            last_failure: None,
            checking: None,
            check_failed: None,
            told: Told::default(),
            to_tell: Vec::new(),
        }
    }

    /// Whether this is still what `saved` was, whether or not it is paused.
    pub(super) fn is_still(&self, saved: &Saved) -> bool {
        let mut trigger = self.trigger.clone();
        trigger.paused = saved.trigger.paused;
        trigger == saved.trigger
            && self.added_by == saved.added_by
            && self.max_mode == saved.max_mode
    }

    /// Whether `trigger` has this one's check, run in the same place, so
    /// that what is seen stays so.
    pub(super) fn checks_as(&self, trigger: &Trigger) -> bool {
        self.once.is_none()
            && !matches!(trigger.when, Some(TriggerTime::Once { .. }))
            && self.trigger.check == trigger.check
            && self.trigger.target == trigger.target
    }

    /// What this one keeps of the `old` it replaces: its runs, which count
    /// towards its limit, and, while its check and where it runs stay, what
    /// that has seen and the run no turn has read yet, though not the session
    /// opened for that under another limit. What no hook heard yet is still
    /// to be told while it is a problem.
    pub(super) fn replace(&mut self, old: Self, now: u64) {
        let checks_as_before = old.checks_as(&self.trigger);
        self.told = old.told;
        if !checks_as_before {
            // A new check just went through.
            self.told.check_passed();
        }
        let same_target = old.trigger.target == self.trigger.target;
        if !same_target {
            self.told.run_read();
        }
        if checks_as_before {
            // Who added it and the mode kept with it limit the new sessions.
            let same_limit = old.added_by == self.added_by && old.max_mode == self.max_mode;
            let same_sessions = (same_limit
                && old.trigger.agent == self.trigger.agent
                && old.trigger.permission_mode == self.trigger.permission_mode)
                || matches!(self.trigger.target, TriggerTarget::Session { .. });
            self.seen = old.seen;
            self.pending = old.pending;
            if let Some(pending) = self.pending.as_mut().filter(|_| !same_sessions) {
                pending.leave_session();
            }
        }
        self.runs = old.runs;
        self.last_run = old.last_run;
        self.last_failure = old.last_failure;
        for held in old.to_tell {
            match held {
                TriggerHold::CheckFailed { .. } if !checks_as_before => {}
                TriggerHold::NotOpened { .. } if !same_target => {}
                // Its limit may be another now.
                TriggerHold::Limit { .. } => {
                    self.told.limit_unheard();
                    if let Err(LimitReached::Runs { until, .. }) =
                        self.runs.admit(now, runs_a_day(&self.trigger))
                    {
                        self.tell_limit(until, now);
                    }
                }
                held => self.to_tell.push(held),
            }
        }
    }

    /// The trigger as a daemon that just started has it.
    pub(super) fn after_restart(mut self) -> Self {
        if self.once.is_some() {
            if self.claimed.is_none() {
                // An opening alone need not have left a session on disk.
                if let Some(pending) = &mut self.pending {
                    pending.session = None;
                }
            }
            return self;
        }
        self.pending = self.pending.map(Pending::after_restart);
        // Every other run waits again.
        self.tell_not_opened(Problem::GivenUp);
        self
    }

    /// Whether it is `session`'s too, whose agent then pauses and removes it
    /// unasked: it runs there, that agent added it, or a run of it is, or was
    /// last, that session's.
    pub(super) fn belongs_to(&self, session: &SessionId) -> bool {
        self.destination() == Some(session)
            || self.added_by.as_ref() == Some(session)
            || self
                .last_run
                .as_ref()
                .is_some_and(|run| run.session == *session)
    }

    /// Whether it sends to `session` each time.
    pub(super) fn targets(&self, session: &SessionId) -> bool {
        matches!(&self.trigger.target, TriggerTarget::Session { session: to } if to == session)
    }

    /// The schedule it runs on by itself now. What was saved had a valid
    /// one.
    pub(super) fn schedule(&self) -> Option<Schedule> {
        if self.once.is_some() && self.pending.as_ref().is_some_and(|run| !run.is_to_retry()) {
            return None;
        }
        let when = self.trigger.when.as_ref().filter(|_| !self.trigger.paused);
        schedule(when).ok().flatten()
    }

    pub(super) fn check(&self, due: Option<u64>) -> Option<Check> {
        self.trigger.check.as_ref().map(|command| Check {
            once: self.once.clone(),
            name: self.trigger.name.clone(),
            command: command.clone(),
            folder: self.folder.clone(),
            due,
            added_by: self.added_by.clone(),
        })
    }

    /// A run with `text`, due at `due`, waits from now on, or joins the one
    /// that already does.
    pub(super) fn wait_with(&mut self, text: String, due: Option<u64>, now: u64) {
        match &mut self.pending {
            Some(pending) => pending.join(&text, due),
            None => self.pending = Some(Pending::new(text, due)),
        }
        self.count(now);
    }

    /// The pending run, whose session could not be opened, waits for one again.
    pub(super) fn try_again(&mut self, now: u64) {
        if let Some(pending) = &mut self.pending {
            pending.start_again();
        }
        self.count(now);
    }

    /// Counts the pending run towards the limit, once.
    fn count(&mut self, now: u64) {
        if let Some(pending) = self.pending.as_mut().filter(|run| !run.counted) {
            pending.counted = true;
            self.runs.record(pending.counts_from(now), now);
        }
    }

    /// The session of the pending run is about to be opened.
    pub(super) fn opening(&mut self, opening: Opening, now: u64) {
        self.count(now);
        if let Some(pending) = &mut self.pending {
            pending.opening(opening);
        }
    }

    /// What came of opening the session of the pending run, which doesn't
    /// count when that failed.
    pub(super) fn opened(&mut self, opened: Opened, now: u64) {
        let Some(pending) = &mut self.pending else {
            return;
        };
        pending.opened(opened, now);
        if pending.waits_until(now).is_none() {
            return;
        }
        if std::mem::take(&mut pending.counted) {
            self.runs.take_back();
        }
        // Until then it may still open at one of the next tries.
        if pending.waits_longest(now) || self.schedule().is_none() {
            self.tell_not_opened(Problem::NotOpened);
        }
    }

    /// `session` is gone.
    pub(super) fn forget(&mut self, session: &SessionId, now: u64) {
        let retry = (self.once.is_some() && self.claimed.is_none()).then_some(now);
        if self
            .pending
            .as_mut()
            .is_some_and(|run| run.forget(session, retry))
        {
            self.tell_not_opened(Problem::Left);
        }
        self.last_run.take_if(|run| &run.session == session);
        self.last_failure.take_if(|run| &run.session == session);
    }

    /// Its check failed with `message`, or went through.
    pub(super) fn check_went(&mut self, failed: Option<String>) {
        self.check_failed = failed.clone();
        match failed {
            Some(message) => self.tell(Problem::CheckFailed, TriggerHold::CheckFailed { message }),
            None => self.told.check_passed(),
        }
    }

    /// Its schedule's run at `now` was refused.
    pub(super) fn held_back(&mut self, refused: &Refused, now: u64) {
        if let Refused::Limit(LimitReached::Runs { until, .. }) = refused {
            self.tell_limit(*until, now);
        }
    }

    fn tell_limit(&mut self, until: u64, now: u64) {
        if self.told.limit_begins(now) {
            self.to_tell.push(TriggerHold::Limit { until });
        }
    }

    fn tell_not_opened(&mut self, problem: Problem) {
        if let Some(message) = self.pending.as_ref().and_then(Pending::not_opened) {
            self.tell(problem, TriggerHold::NotOpened { message });
        }
    }

    fn tell(&mut self, problem: Problem, held: TriggerHold) {
        if self.told.begins(problem) {
            self.to_tell.push(held);
        }
    }

    /// What is to be told of it.
    pub(super) fn take_held(&mut self) -> impl Iterator<Item = HeldTrigger> + '_ {
        let held = std::mem::take(&mut self.to_tell);
        held.into_iter().map(|held| HeldTrigger {
            name: self.trigger.name.clone(),
            target: self.trigger.target.clone(),
            held,
        })
    }

    /// The pending run, for a turn that is about to read it.
    pub(super) fn take(&mut self, now: u64) -> Option<Run> {
        self.pending.as_ref().filter(|run| run.waits())?;
        self.count(now);
        let unfinished = match &self.trigger.target {
            TriggerTarget::Workspace { .. } => {
                let last = self.last_run.as_ref().filter(|run| run.failed());
                last.map(|run| run.session.clone())
            }
            _ => None,
        };
        let pending = self.pending.as_mut()?;
        Some(Run {
            once: self.once.clone(),
            name: self.trigger.name.clone(),
            prompt: self.trigger.prompt.clone(),
            text: pending.take(),
            at: now,
            due: pending.due.filter(|due| now.saturating_sub(*due) > LATE),
            unfinished,
        })
    }

    /// A turn read `run`, which is the last one now.
    pub(super) fn taken(&mut self, run: LastRun) {
        self.told.run_read();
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
    pub(super) fn continued(&mut self, turn: &TurnId) {
        for run in self.read_runs_mut() {
            if matches!(&run.turn, RunTurn::CutOff(cut_off) if cut_off == turn) {
                run.turn = RunTurn::UnderWay;
            }
        }
    }

    /// Until when no run starts by itself, as the session of the last one
    /// could not be opened.
    pub(super) fn waits_until(&self, now: u64) -> Option<u64> {
        self.pending.as_ref()?.waits_until(now)
    }

    /// Whether a run may start at `now`. One that joins a pending run always
    /// may, unless that starts it again, as one that fails each time must
    /// not go on for ever, or a turn has that one, as this is then the next.
    pub(super) fn admit(&self, now: u64) -> Result<(), Refused> {
        if let Some(until) = self.waits_until(now) {
            let seconds = until - now;
            return Err(Refused::TriedLater { seconds });
        }
        match &self.pending {
            Some(pending) if pending.is_unheard() => Ok(()),
            Some(_) | None => Ok(self.runs.admit(now, runs_a_day(&self.trigger))?),
        }
    }

    /// Whether the pending run, whose session could not be opened, may be
    /// tried again at `now`.
    pub(super) fn may_retry(&self, now: u64) -> bool {
        self.pending.as_ref().is_some_and(Pending::is_to_retry) && self.admit(now).is_ok()
    }

    /// The session that is to take the pending run, once there is one.
    pub(super) fn destination(&self) -> Option<&SessionId> {
        match &self.trigger.target {
            TriggerTarget::Session { session } => Some(session),
            _ => self.pending.as_ref()?.session.as_ref(),
        }
    }

    pub(super) fn listed<Z: TimeZone>(
        &self,
        now: u64,
        zone: &Z,
        state: &impl Fn(&SessionId) -> Option<JobState>,
    ) -> ListedTrigger {
        // A copy, so that looking starts no run.
        let mut since = self.since;
        let next = self
            .schedule()
            .map(|schedule| match since.look(schedule, now, zone) {
                Look::Due(_) => now,
                Look::At(next) => next,
            })
            .map(|next| self.waits_until(now).unwrap_or(next));
        let last_run = self.last_run.as_ref().and_then(|run| {
            // Unknown once its job is forgotten.
            Some(TriggerRun::new(
                run.at,
                run.due,
                run.session.clone(),
                state(&run.session)?,
            ))
        });
        ListedTrigger::new(self.trigger.clone(), next, last_run, self.held(now))
            .added_by(self.added_by.clone())
            .last_failure(self.shown_failure(now))
    }

    /// The last run whose turn did not finish, for a day.
    fn shown_failure(&self, now: u64) -> Option<TriggerFailure> {
        self.read_runs()
            .find(|run| run.failed())
            .filter(|run| now.saturating_sub(run.at) < DAY)
            .map(|run| TriggerFailure::new(run.at, run.session.clone()))
    }

    fn held(&self, now: u64) -> Option<TriggerHold> {
        if self.claimed.is_some() {
            return Some(TriggerHold::NotOpened { message: "Delivery unconfirmed. Check the session before replacing or removing this trigger.".into() });
        }
        if let Some(message) = self.check_failed.clone() {
            return Some(TriggerHold::CheckFailed { message });
        }
        if let Some(message) = self.pending.as_ref().and_then(Pending::not_opened) {
            return Some(TriggerHold::NotOpened { message });
        }
        if self.pending.as_ref().is_some_and(Pending::waits) {
            return Some(TriggerHold::Waiting);
        }
        match self.runs.admit(now, runs_a_day(&self.trigger)) {
            Err(LimitReached::Runs { until, .. }) => Some(TriggerHold::Limit { until }),
            Err(LimitReached::Triggers) | Ok(()) => None,
        }
    }
}
