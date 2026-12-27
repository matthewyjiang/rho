//! One trigger as it was set, and where it stands.

use std::path::PathBuf;

use chrono::{NaiveTime, TimeZone};
use rho_protocol::{
    JobState, ListedTrigger, SessionId, Trigger, TriggerFailure, TriggerHold, TriggerItems,
    TriggerRun, TriggerTarget, TriggerTime,
};
use serde::{Deserialize, Deserializer, Serialize};

use crate::{app::session_control::Refusal, caller_context::ModeCap, permission::PermissionMode};

use super::{
    book::Checked,
    due::{Look, Schedule, Since},
    lane::{item_of, Lane, Lanes, ITEMS},
    limits::{runs_a_day, LimitReached, RecentRuns, DAY, MAY_RUN_A_DAY, SHORTEST_EVERY},
    rights::Rights,
    run::{LastRun, Opened, Opening, Pending, Run, LATE},
    seen::{fitted, lines_of, Room, Seen},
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
    #[error("each item gets a new session, so this can't send to session {}: give a folder to open them in instead, as `workspace`, or leave out `per_item`", .0.as_str())]
    ItemsInOneSession(SessionId),
    #[error("a session for each item needs a check, a command that prints one line for each item; to send the lines yourself, leave out the time and use `rho triggers run NAME --stdin`")]
    NoItems,
    /// Nothing of a text for a trigger with items is sent, unless all is.
    #[error("nothing was sent: {0}")]
    NoRoom(NoRoom),
    #[error("this Rho does not know that permission mode")]
    UnknownMode,
    /// The agent of its new sessions can't be found, and why.
    #[error("{0}")]
    Agent(String),
    #[error("a time of day is written as 09:00, not `{0}`")]
    TimeOfDay(String),
    #[error("this Rho does not know that kind of trigger")]
    UnknownKind,
    #[error("once needs a future timestamp, or a check and interval, and no daily limit or sessions for each item")]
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

/// Why a line for a trigger with items has to wait.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum NoRoom {
    #[error("with what waits already, it is longer than {max_bytes} bytes")]
    Size { max_bytes: usize },
    #[error("it needs more runs than are left of its limit in 24 hours; send fewer items, or raise the limit")]
    Limit(LimitReached),
    #[error("each of its {ITEMS} sessions has work, so there is none for another item")]
    Sessions,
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
    /// The id of a one-time trigger, which tells it from one of its name that
    /// it replaced, whose check or turn may still be under way.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) once: Option<String>,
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
    #[serde(flatten)]
    pub(super) lanes: Lanes,
    /// How many new lines of its last check found no room.
    #[serde(skip)]
    pub(super) without_room: u32,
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
        if trigger.daily_limit.is_some()
            || trigger.per_item
            || trigger.check.is_some() != every_seconds.is_some())
    {
        return Err(Refused::Once);
    }
    if trigger.per_item {
        if let TriggerTarget::Session { session } = &trigger.target {
            return Err(Refused::ItemsInOneSession(session.clone()));
        }
        if trigger.when.is_some() && trigger.check.is_none() {
            return Err(Refused::NoItems);
        }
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
            trigger,
            folder,
            added_by: adder.map(|adder| adder.session.clone()),
            max_mode: adder.map(|adder| adder.mode),
            since: Since::new(now),
            seen: Seen::default(),
            runs: RecentRuns::default(),
            lanes: Lanes::default(),
            without_room: 0,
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
            && self.trigger.per_item == trigger.per_item
    }

    /// What this one keeps of the `old` it replaces: its runs, which count
    /// towards its limit, and, while its check and where it runs stay, what
    /// that has seen and the run no turn has read yet, though not the session
    /// opened for that under another limit. With items, no session opened for
    /// something else goes on: they are forgotten. What no hook heard yet is
    /// still to be told while it is a problem.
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
        // Who added it and the mode kept with it limit the new sessions.
        let same_limit = old.added_by == self.added_by && old.max_mode == self.max_mode;
        let same_sessions = (same_target
            && same_limit
            && old.trigger.agent == self.trigger.agent
            && old.trigger.permission_mode == self.trigger.permission_mode)
            || matches!(self.trigger.target, TriggerTarget::Session { .. });
        if old.trigger.per_item == self.trigger.per_item {
            self.lanes = old.lanes;
        }
        for lane in self.lanes.iter_mut() {
            if !checks_as_before {
                lane.pending = None;
            } else if let Some(pending) = lane.pending.as_mut().filter(|_| !same_sessions) {
                pending.leave_session();
            }
            if self.trigger.per_item && !same_sessions {
                (lane.last_run, lane.last_failure) = (None, None);
            }
        }
        self.lanes.drop_empty();
        if checks_as_before {
            self.seen = old.seen;
            self.without_room = old.without_room;
        }
        self.runs = old.runs;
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
        for lane in self.lanes.iter_mut() {
            lane.pending = lane.pending.take().map(Pending::after_restart);
        }
        // Every other run waits again.
        self.tell_not_opened(Problem::GivenUp, self.not_opened());
        self
    }

    /// Whether it is `session`'s too, whose agent then pauses and removes it
    /// unasked: it runs there, that agent added it, or a run of it is, or was
    /// last, that session's. One with items is no item's session's, as that
    /// would stop the others too.
    pub(super) fn belongs_to(&self, session: &SessionId) -> bool {
        let lane = self.lanes.shared();
        let last = lane.last_run.as_ref().map(|run| &run.session);
        self.added_by.as_ref() == Some(session)
            || lane.destination(&self.trigger) == Some(session)
            || last == Some(session)
    }

    /// Whether it sends to `session` each time.
    pub(super) fn targets(&self, session: &SessionId) -> bool {
        matches!(&self.trigger.target, TriggerTarget::Session { session: to } if to == session)
    }

    /// Whether it is a one-time trigger that has its result, the only one it
    /// takes. A run given up lost it.
    pub(super) fn has_once_result(&self) -> bool {
        let has_result = |run: &Pending| !run.is_given_up();
        self.once.is_some() && self.lanes.shared().pending.as_ref().is_some_and(has_result)
    }

    /// Whether what is new may go to `session` after a run it read: it is the
    /// trigger's one session, or an item's.
    pub(super) fn returns_to(&self, session: &SessionId) -> bool {
        self.targets(session) || (self.trigger.per_item && self.lane_of(session).is_some())
    }

    /// The lane whose run goes to `session`.
    fn lane_of(&self, session: &SessionId) -> Option<&Lane> {
        let mut lanes = self.lanes.iter();
        lanes.find(|lane| lane.destination(&self.trigger) == Some(session))
    }

    /// Whether a run waits for `session` to take it.
    pub(super) fn waits_for(&self, session: &SessionId) -> bool {
        self.lane_of(session).is_some_and(Lane::waits)
    }

    /// The schedule it runs on by itself now. What was saved had a valid
    /// one.
    pub(super) fn schedule(&self) -> Option<Schedule> {
        let waiting = self.lanes.shared().pending.as_ref();
        if self.once.is_some() && waiting.is_some_and(|run| !run.is_to_retry()) {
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
    pub(super) fn wait_with(&mut self, text: &str, due: Option<u64>, now: u64) {
        let lane = self.lanes.shared_mut();
        lane.wait_with(text, due, &mut self.runs, now);
    }

    /// Its check went through and `printed` that. What is new waits for a
    /// session, `max_bytes` of it at most.
    ///
    /// # Errors
    ///
    /// When it ran as often as it may, or all it found has to wait for room.
    pub(super) fn checked(
        &mut self,
        printed: &str,
        due: Option<u64>,
        max_bytes: usize,
        now: u64,
    ) -> Result<Checked, Refused> {
        self.check_went(/*failed*/ None);
        // Before the lines count as seen, which a run refused must not do.
        if self.lanes.shared().waits_until(now).is_none() {
            if let Err(refused) = self.admit(now) {
                // Who runs it by hand reads that in the answer.
                if due.is_some() {
                    self.held_back(&refused, now);
                }
                return Err(refused);
            }
        }
        if self.once.is_some() {
            if printed.trim().is_empty() {
                return Ok(Checked::Nothing);
            }
            self.wait_with(&fitted(printed, max_bytes), due, now);
            return Ok(Checked::Waits {
                item: String::new(),
            });
        }
        let mut seen = std::mem::take(&mut self.seen);
        let mut room = Room::new(self.lanes.waiting_bytes(), max_bytes);
        let (mut first, mut without_room, mut why) = (None, 0, None);
        seen.take_new(printed, |line| {
            let fits = room.fits_cut(line).then_some(());
            let taken = fits.ok_or(NoRoom::Size { max_bytes });
            match taken.and_then(|()| self.take_line(line, due, &mut room, now)) {
                Ok(item) => {
                    first.get_or_insert(item);
                    true
                }
                Err(no_room) => {
                    without_room += 1;
                    if let (NoRoom::Limit(reached), Some(_)) = (&no_room, due) {
                        self.held_back(&Refused::Limit(reached.clone()), now);
                    }
                    why.get_or_insert(no_room);
                    false
                }
            }
        });
        self.seen = seen;
        let per_item = self.trigger.per_item;
        self.without_room = if per_item { without_room } else { 0 };
        let retried = self.retry_waiting(due, now);
        match (first.or(retried), why) {
            (Some(item), _) => Ok(Checked::Waits { item }),
            (None, Some(NoRoom::Limit(reached))) => Err(reached.into()),
            (None, Some(no_room)) if per_item => Err(Refused::NoRoom(no_room)),
            (None, _) => Ok(Checked::Nothing),
        }
    }

    /// All the lines of `text` wait for the sessions of their items, and the
    /// first one's item; `None` when it has no lines.
    ///
    /// # Errors
    ///
    /// Why not all of them can. Some may wait already, so drop the change.
    pub(super) fn take_text(
        &mut self,
        text: &str,
        max_bytes: usize,
        now: u64,
    ) -> Result<Option<String>, Refused> {
        let mut room = Room::new(self.lanes.waiting_bytes(), max_bytes);
        let mut first = None;
        for line in lines_of(text) {
            if !room.fits(line) {
                return Err(Refused::NoRoom(NoRoom::Size { max_bytes }));
            }
            let taken = self.take_line(line, /*due*/ None, &mut room, now);
            first.get_or_insert(taken.map_err(Refused::NoRoom)?);
        }
        Ok(first)
    }

    /// `line`, for which there is `room`, waits for the session of its item,
    /// which this returns.
    fn take_line(
        &mut self,
        line: &str,
        due: Option<u64>,
        room: &mut Room,
        now: u64,
    ) -> Result<String, NoRoom> {
        let mut text = String::new();
        if !self.trigger.per_item {
            room.push(line, &mut text);
            self.wait_or_add(&text, due, now);
            return Ok(String::new());
        }
        let item = item_of(line);
        let lane = self.lanes.get_mut(&item);
        let is_new = lane.is_none();
        let waiting = lane.and_then(|lane| lane.pending.as_mut());
        if let Some(pending) = waiting.filter(|run| run.takes_more(now)) {
            room.push(line, &mut text);
            pending.join_unread(&text, due);
            return Ok(item);
        }
        let limit = runs_a_day(&self.trigger);
        self.runs
            .admit_beside(self.lanes.owed(), now, limit)
            .map_err(NoRoom::Limit)?;
        if is_new && !self.lanes.make_room() {
            return Err(NoRoom::Sessions);
        }
        room.push(line, &mut text);
        let lane = self.lanes.for_news(&item);
        lane.wait_with(&text, due, &mut self.runs, now);
        Ok(item)
    }

    /// `text` waits as in [`Self::wait_with`], but starts the run that waits
    /// no sooner than its next try.
    fn wait_or_add(&mut self, text: &str, due: Option<u64>, now: u64) {
        let pending = self.lanes.shared_mut().pending.as_mut();
        match pending.filter(|run| run.waits_until(now).is_some()) {
            Some(pending) => pending.add(text, due),
            None => self.wait_with(text, due, now),
        }
    }

    /// With nothing new, a run no session has read yet is tried again, but
    /// not one given up, whose text is gone. One with an item only once it has
    /// no session: else that reads it, and trying again would count each time.
    /// The item of the first.
    fn retry_waiting(&mut self, due: Option<u64>, now: u64) -> Option<String> {
        if !self.trigger.per_item {
            let waits = self.lanes.shared().waits();
            return waits.then(|| {
                self.wait_or_add("", due, now);
                String::new()
            });
        }
        let limit = runs_a_day(&self.trigger);
        let (owed, mut first) = (self.lanes.owed(), None);
        for lane in self.lanes.iter_mut() {
            let left = lane.pending.as_ref().is_some_and(Pending::is_left);
            if !(left || lane.is_to_retry(now)) {
                continue;
            }
            if self.runs.admit_beside(owed, now, limit).is_err() {
                break;
            }
            lane.wait_with("", due, &mut self.runs, now);
            first.get_or_insert_with(|| lane.item.clone());
        }
        first
    }

    /// Each pending run whose session could not be opened, and may be tried
    /// again at `now`, waits for one again.
    pub(super) fn try_again(&mut self, now: u64) {
        let (limit, owed) = (runs_a_day(&self.trigger), self.lanes.owed());
        for lane in self.lanes.iter_mut().filter(|lane| lane.is_to_retry(now)) {
            if self.runs.admit_beside(owed, now, limit).is_ok() {
                lane.try_again(&mut self.runs, now);
            }
        }
    }

    /// The session of the pending run of `item` is about to be opened.
    pub(super) fn opening(&mut self, item: &str, opening: Opening, now: u64) {
        let Some(lane) = self.lanes.get_mut(item) else {
            return;
        };
        lane.count(&mut self.runs, now);
        if let Some(pending) = &mut lane.pending {
            pending.opening(opening);
        }
    }

    /// What came of `opening`, the session of a pending run, which doesn't
    /// count when that failed. Whether a run still waited to hear.
    pub(super) fn opened(&mut self, opening: Opening, opened: Opened, now: u64) -> bool {
        let pending = self.lanes.waiting_on(opening);
        let Some(pending) = pending.and_then(|lane| lane.pending.as_mut()) else {
            return false;
        };
        pending.opened(opened, now);
        if pending.waits_until(now).is_none() {
            return true;
        }
        if std::mem::take(&mut pending.counted) {
            self.runs.take_back();
        }
        let (longest, message) = (pending.waits_longest(now), pending.not_opened());
        // Until then it may still open at one of the next tries.
        if longest || self.schedule().is_none() {
            self.tell_not_opened(Problem::NotOpened, message);
        }
        true
    }

    /// `session` is gone.
    pub(super) fn forget(&mut self, session: &SessionId, now: u64) {
        let retry = self.once.is_some().then_some(now);
        let mut left = None;
        for lane in self.lanes.iter_mut() {
            if lane.forget(session, retry) {
                left = lane.not_opened();
            }
        }
        self.lanes.drop_empty();
        self.tell_not_opened(Problem::Left, left);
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

    fn not_opened(&self) -> Option<String> {
        self.lanes.iter().find_map(Lane::not_opened)
    }

    fn tell_not_opened(&mut self, problem: Problem, message: Option<String>) {
        if let Some(message) = message {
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

    /// The run that waits for `session`, for a turn that is about to read it.
    pub(super) fn take(&mut self, session: &SessionId, now: u64) -> Option<Run> {
        let item = self
            .lane_of(session)
            .filter(|lane| lane.waits())?
            .item
            .clone();
        let lane = self.lanes.get_mut(&item)?;
        lane.count(&mut self.runs, now);
        let unfinished = match &self.trigger.target {
            // With items, it is this session itself.
            TriggerTarget::Workspace { .. } if !self.trigger.per_item => {
                let last = lane.last_run.as_ref().filter(|run| run.failed());
                last.map(|run| run.session.clone())
            }
            _ => None,
        };
        let pending = lane.pending.as_mut()?;
        Some(Run {
            once: self.once.clone(),
            name: self.trigger.name.clone(),
            item,
            prompt: self.trigger.prompt.clone(),
            text: pending.take(),
            at: now,
            due: pending.due.filter(|due| now.saturating_sub(*due) > LATE),
            unfinished,
        })
    }

    /// A turn of `run`'s session read its run of `item`, which is that item's
    /// last one now.
    pub(super) fn taken(&mut self, item: &str, run: LastRun) {
        let Some(lane) = self.lanes.get_mut(item) else {
            return;
        };
        // Its item was forgotten meanwhile, as the trigger changed.
        let forgotten =
            self.trigger.per_item && lane.destination(&self.trigger) != Some(&run.session);
        lane.pending = lane.pending.take().and_then(Pending::read);
        if !forgotten {
            lane.taken(run);
        }
        self.lanes.drop_empty();
        if self.not_opened().is_none() {
            self.told.run_read();
        }
    }

    /// Until when no run starts by itself, as the session of the last one
    /// could not be opened. With items, the others go on.
    pub(super) fn waits_until(&self, now: u64) -> Option<u64> {
        self.lanes.shared().waits_until(now)
    }

    /// When an item's session that could not be opened is tried again.
    pub(super) fn next_try(&self, now: u64) -> Option<u64> {
        let lanes = self.lanes.iter();
        lanes.filter_map(|lane| lane.waits_until(now)).min()
    }

    /// Whether a run may start at `now`. One that joins a pending run always
    /// may, unless that starts it again, as one that fails each time must
    /// not go on for ever, or a turn has that one, as this is then the next.
    /// With items, each line is asked for ([`Self::take_line`]).
    pub(super) fn admit(&self, now: u64) -> Result<(), Refused> {
        if self.trigger.per_item {
            return Ok(());
        }
        if let Some(until) = self.waits_until(now) {
            let seconds = until - now;
            return Err(Refused::TriedLater { seconds });
        }
        match &self.lanes.shared().pending {
            Some(pending) if pending.is_unheard() => Ok(()),
            Some(_) | None => Ok(self.runs.admit(now, runs_a_day(&self.trigger))?),
        }
    }

    /// Whether a pending run, whose session could not be opened, may be
    /// tried again at `now`.
    pub(super) fn may_retry(&self, now: u64) -> bool {
        self.lanes.iter().any(|lane| lane.is_to_retry(now))
            && self
                .runs
                .admit_beside(self.lanes.owed(), now, runs_a_day(&self.trigger))
                .is_ok()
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
        let last_runs = self.lanes.iter().filter_map(|lane| lane.last_run.as_ref());
        // Unknown once its job is forgotten.
        let runs: Vec<(&LastRun, JobState)> = last_runs
            .filter_map(|run| Some((run, state(&run.session)?)))
            .collect();
        let last_run = runs
            .iter()
            .max_by_key(|(run, state)| (pressing(run, *state, now), run.at))
            .map(|(run, state)| TriggerRun::new(run.at, run.due, run.session.clone(), *state));
        let listed = ListedTrigger::new(self.trigger.clone(), next, last_run, self.held(now))
            .added_by(self.added_by.clone())
            .last_failure(self.shown_failure(now));
        if !self.trigger.per_item {
            return listed;
        }
        let asks = |(_, state): &&(&LastRun, JobState)| *state == JobState::WaitingForInput;
        listed.per_item(TriggerItems::new(
            count(self.lanes.items()),
            self.lanes
                .items()
                .rev()
                .take(3)
                .map(|lane| lane.item.clone())
                .collect(),
            count(runs.iter().filter(asks)),
            self.without_room,
        ))
    }

    /// The last run whose turn did not finish, for a day.
    fn shown_failure(&self, now: u64) -> Option<TriggerFailure> {
        self.lanes
            .iter()
            .flat_map(Lane::read_runs)
            .filter(|run| run.failed() && now.saturating_sub(run.at) < DAY)
            .max_by_key(|run| run.at)
            .map(|run| TriggerFailure::new(run.at, run.session.clone()))
    }

    fn held(&self, now: u64) -> Option<TriggerHold> {
        if let Some(message) = self.check_failed.clone() {
            return Some(TriggerHold::CheckFailed { message });
        }
        if let Some(message) = self.not_opened() {
            return Some(TriggerHold::NotOpened { message });
        }
        if self.lanes.iter().any(Lane::waits) {
            return Some(TriggerHold::Waiting);
        }
        match self.runs.admit(now, runs_a_day(&self.trigger)) {
            Err(LimitReached::Runs { until, .. }) => Some(TriggerHold::Limit { until }),
            Err(LimitReached::Triggers) | Ok(()) => None,
        }
    }
}

/// How much the last run of an item asks for a look, beside those of others.
fn pressing(run: &LastRun, state: JobState, now: u64) -> u8 {
    match state {
        JobState::WaitingForInput => 3,
        state if state.in_progress() => 2,
        // An older one is no news.
        _ if run.failed() && now.saturating_sub(run.at) < DAY => 1,
        _ => 0,
    }
}

fn count<T>(items: impl Iterator<Item = T>) -> u32 {
    u32::try_from(items.count()).unwrap_or(u32::MAX)
}
