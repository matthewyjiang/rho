//! A run of one trigger, from when it is due until a turn read it.

use rho_protocol::{SessionId, TurnId};
use serde::{Deserialize, Serialize};

use super::{check::DEADLINE, limits::SHORTEST_EVERY, service::CLOCK_LOOK};

/// From how many seconds on a run counts as late. A run no one would call
/// late takes up to this long: the clock was just looked at, every other
/// trigger starts first, and the check takes all the time it has.
pub(super) const LATE: u64 = CLOCK_LOOK.as_secs() + SHORTEST_EVERY + DEADLINE.as_secs();

/// How often a run is handed over before it is given up, when Rho stopped
/// each time before a turn read it: one that brings Rho down must not do so
/// at each start. More than once, since it may have had no part in it.
pub(super) const TRIES: u8 = 3;

/// The longest a run whose session can't be opened waits for its next try, in
/// seconds.
const LONGEST_WAIT: u64 = 60 * 60;

/// One opening of a session for a run, told apart from any before it, whose
/// run may have been given up or left since.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Opening(pub(super) u64);

/// A run no turn has read yet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Pending {
    /// The new lines, or the text it was run with; empty without either.
    /// What later runs bring joins it.
    pub(super) text: String,
    /// When it was due; `None` for one started by hand.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) due: Option<u64>,
    /// The session opened for it, when each run gets a new one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) session: Option<SessionId>,
    /// How often it was handed over, to a session being opened or to a turn,
    /// with nothing heard since. Saved before each time, so one left when
    /// Rho starts was cut short. At [`TRIES`] it was given up.
    #[serde(default)]
    tries: u8,
    /// Whether it counts towards its trigger's limit: from when it waits, but
    /// no longer once its session could not be opened, until the next try.
    #[serde(default = "yes")]
    pub(super) counted: bool,
    /// When the last run that joined it was due, which it counts from; `None`
    /// for one started by hand, which counts from when it is counted. Not
    /// [`Self::due`], or a run held for days would count for none of them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    counts_from: Option<u64>,
    /// How often in a row its session could not be opened.
    #[serde(default, skip_serializing_if = "is_zero")]
    failures: u32,
    /// Until this unix second it is not tried again by itself. A restart
    /// tries it at once.
    #[serde(skip)]
    waits_until: u64,
    /// The opening of its session that is under way, or tried again soon.
    #[serde(skip)]
    pub(super) opening: Option<Opening>,
    /// Where it is. After a restart it waits again.
    #[serde(skip)]
    place: Place,
}

/// Before a run that was not opened stopped counting, each one did.
fn yes() -> bool {
    true
}

fn is_zero(count: &u32) -> bool {
    *count == 0
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum Place {
    /// It waits for its session to be opened, or to hear of it.
    #[default]
    Waiting,
    /// Its session is being opened, or is to be tried again.
    Opening,
    /// A session was opened for it, or gave it back. Should that one leave
    /// without taking it, only another run opens it again: one that fails
    /// each time must not be opened over and over.
    Opened,
    /// A turn has this much of its text, and is about to read it. It is not
    /// its session's any more once `left`: should the turn give it back,
    /// another is opened for it.
    Taken { bytes: usize, left: bool },
    /// Its session could not be opened, and why. It is tried again, and one
    /// that someone opens meanwhile takes it.
    Failed(String),
    /// The session opened for it alone is gone. The next run opens another.
    Left,
    /// It was cut short too often. Nothing takes it until another run comes.
    GivenUp,
}

impl Pending {
    pub(super) fn new(text: String, due: Option<u64>) -> Self {
        Self {
            text,
            due,
            session: None,
            tries: 0,
            counted: false,
            counts_from: due,
            failures: 0,
            waits_until: 0,
            opening: None,
            place: Place::Waiting,
        }
    }

    /// Another run, due at `due`, joins this one. While a turn has this one, a
    /// run without text is no news: the prompt is about to be read.
    pub(super) fn join(&mut self, text: &str, due: Option<u64>) {
        if !self.is_unheard() {
            self.counts_from = None;
        }
        self.add(text, due);
        self.start_again();
    }

    /// What another run, due at `due`, brings waits with this one, which
    /// starts no sooner for it.
    pub(super) fn add(&mut self, text: &str, due: Option<u64>) {
        self.text.push_str(text);
        self.counts_from = due.or(self.counts_from);
    }

    /// More lines of its item join it. The session opened for it reads them
    /// with the rest, so they start no run of their own.
    pub(super) fn join_unread(&mut self, text: &str, due: Option<u64>) {
        self.add(text, due);
        if self.place == Place::Opened {
            // Opened again should it have left, and not counted again.
            self.place = Place::Waiting;
        }
    }

    /// Whether what [`Self::join_unread`] adds goes with a run that counts
    /// already, or will.
    pub(super) fn takes_more(&self, now: u64) -> bool {
        self.is_unheard()
            || self.place == Place::Opened
            || self.waits_until(now).is_some()
            || self.is_owed()
    }

    /// Whether a run is to come of it that doesn't count yet: what came
    /// while a turn had the rest.
    pub(super) fn is_owed(&self) -> bool {
        match self.place {
            Place::Taken { bytes, .. } => self.text.len() > bytes,
            Place::Waiting | Place::Opening => !self.counted,
            Place::Opened | Place::Failed(_) | Place::Left | Place::GivenUp => false,
        }
    }

    /// Whether the session opened for it alone is gone.
    pub(super) fn is_left(&self) -> bool {
        self.place == Place::Left
    }

    /// It waits for a session again, if it was held.
    pub(super) fn start_again(&mut self) {
        if self.is_held() {
            if self.place == Place::GivenUp {
                self.tries = 0;
            }
            self.counted = false;
            self.place = Place::Waiting;
        }
    }

    /// The time its trigger's limit counts it from, counted at `now`.
    pub(super) fn counts_from(&self, now: u64) -> u64 {
        self.counts_from.unwrap_or(now)
    }

    /// Whether nothing happens with it by itself, until another run starts
    /// it again.
    pub(super) fn is_held(&self) -> bool {
        match self.place {
            Place::Waiting | Place::Opening | Place::Taken { .. } => false,
            Place::Opened | Place::Failed(_) | Place::Left | Place::GivenUp => true,
        }
    }

    /// Whether it was given up, and its text with it.
    pub(super) fn is_given_up(&self) -> bool {
        self.place == Place::GivenUp
    }

    /// The unix second its next try waits for, if that is after `now`.
    pub(super) fn waits_until(&self, now: u64) -> Option<u64> {
        // One further off was set by a clock since set back.
        let waits = (1..=self.wait()).contains(&self.waits_until.checked_sub(now)?);
        (self.is_held() && waits).then_some(self.waits_until)
    }

    /// Whether its next try waits as long as one ever does.
    pub(super) fn waits_longest(&self, now: u64) -> bool {
        self.waits_until(now) == Some(now + LONGEST_WAIT)
    }

    /// The seconds from its last failed try to the next, twice as long each
    /// time.
    fn wait(&self) -> u64 {
        let doublings = self.failures.saturating_sub(1).min(6);
        (SHORTEST_EVERY << doublings).min(LONGEST_WAIT)
    }

    /// Whether its session could not be opened, so that it is tried again.
    pub(super) fn is_to_retry(&self) -> bool {
        matches!(self.place, Place::Failed(_))
    }

    /// Its next try waits no longer, nor do those after it.
    pub(super) fn end_wait(&mut self) {
        (self.failures, self.waits_until) = (0, 0);
    }

    /// The run as Rho finds it when it starts. One that gets a new session
    /// gets another, since the one opened for it may never have been saved;
    /// one given up loses its text, which may be what brought Rho down.
    pub(super) fn after_restart(self) -> Self {
        if self.tries < TRIES {
            return Self {
                session: None,
                ..self
            };
        }
        Self {
            tries: self.tries,
            place: Place::GivenUp,
            ..Self::new(String::new(), None)
        }
    }

    /// Whether a turn may take it.
    pub(super) fn waits(&self) -> bool {
        !matches!(self.place, Place::Taken { .. } | Place::GivenUp)
    }

    /// Why no session has it, if one should.
    pub(super) fn not_opened(&self) -> Option<String> {
        match &self.place {
            Place::Failed(why) => Some(why.clone()),
            Place::Left => Some("its session closed before it read this run".into()),
            Place::GivenUp => Some(format!(
                "Rho stopped {TRIES} times while this run started, so it was given up"
            )),
            Place::Waiting | Place::Opening | Place::Opened | Place::Taken { .. } => None,
        }
    }

    /// Whether its session is to be opened for it.
    pub(super) fn is_to_open(&self) -> bool {
        self.place == Place::Waiting
    }

    /// Whether its session has yet to hear of it, should it not be loaded.
    pub(super) fn is_unheard(&self) -> bool {
        matches!(self.place, Place::Waiting | Place::Opening)
    }

    /// Its session is about to be opened.
    pub(super) fn opening(&mut self, opening: Opening) {
        self.tries += 1;
        self.opening = Some(opening);
        if self.place == Place::Waiting {
            self.place = Place::Opening;
        }
    }

    /// What came of opening its session, whose turn may have taken the run
    /// before this was heard. One that failed no longer counts, and its next
    /// try waits.
    pub(super) fn opened(&mut self, opened: Opened, now: u64) {
        self.tries = self.tries.saturating_sub(1);
        let place = match opened {
            Opened::Session(session) => {
                self.session = Some(session);
                self.end_wait();
                Place::Opened
            }
            Opened::Failed(why) => Place::Failed(why),
            Opened::Busy => return,
        };
        self.opening = None;
        if self.place == Place::Opening {
            if let Place::Failed(_) = place {
                self.failures += 1;
                self.waits_until = now + self.wait();
            }
            self.place = place;
        }
    }

    /// Its session, busy before, is to be opened again.
    pub(super) fn retry(&mut self) {
        self.opening = None;
        if self.place == Place::Opening {
            self.place = Place::Waiting;
        }
    }

    /// `session` was deleted, or left before it saved anything. A run opened
    /// for it alone normally waits for the next run. A one-time trigger has
    /// no next run, so it is tried again after the usual delay.
    pub(super) fn forget(&mut self, session: &SessionId, retry_from: Option<u64>) -> bool {
        if self.session.as_ref() != Some(session) {
            return false;
        }
        self.session = None;
        let left = self.place == Place::Opened;
        if left {
            if let Some(now) = retry_from {
                self.place = Place::Failed("its session closed before it read this run".into());
                self.waits_until = now + self.wait();
            } else {
                self.place = Place::Left;
            }
        }
        left
    }

    /// The session opened for it, or being opened, is not for its trigger as
    /// that is now, so it gets another. A turn that has it reads it as it was.
    pub(super) fn leave_session(&mut self) {
        (self.session, self.opening) = (None, None);
        match self.place {
            Place::Opening => {
                // Nothing is heard of that opening.
                self.tries = self.tries.saturating_sub(1);
                self.place = Place::Waiting;
            }
            Place::Opened => self.place = Place::Waiting,
            Place::Taken { ref mut left, .. } => *left = true,
            Place::Failed(_) => self.end_wait(),
            Place::Waiting | Place::Left | Place::GivenUp => {}
        }
    }

    /// Its text, for a turn that is about to read it.
    pub(super) fn take(&mut self) -> String {
        self.end_wait();
        self.tries += 1;
        self.place = Place::Taken {
            bytes: self.text.len(),
            left: false,
        };
        self.text.clone()
    }

    /// The turn that had it ended without reading it. One that came since,
    /// for a trigger added anew meanwhile, is not that turn's.
    pub(super) fn give_back(&mut self) {
        if let Place::Taken { left, .. } = self.place {
            self.tries = self.tries.saturating_sub(1);
            self.place = if left { Place::Waiting } else { Place::Opened };
        }
    }

    /// The turn that had it read it: what is left is what came since.
    pub(super) fn read(mut self) -> Option<Self> {
        let Place::Taken { bytes, .. } = self.place else {
            return Some(self);
        };
        let rest = self.text.split_off(bytes);
        (!rest.is_empty()).then(|| Self {
            counts_from: self.counts_from,
            ..Self::new(rest, None)
        })
    }
}

/// What came of opening a session for a run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Opened {
    Session(SessionId),
    /// It can't be opened, and why.
    Failed(String),
    /// Another process has it open: it is tried again.
    Busy,
}

/// A run a turn read.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct LastRun {
    pub(super) at: u64,
    /// When it was due, if it was late.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) due: Option<u64>,
    pub(super) session: SessionId,
    /// Where the turn that read it is. One an earlier Rho saved, which did
    /// not say, counts as done.
    #[serde(default, skip_serializing_if = "RunTurn::is_done")]
    pub(super) turn: RunTurn,
}

/// Where the turn that read a run is.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RunTurn {
    UnderWay,
    /// It finished, or a person cancelled it.
    #[default]
    Done,
    /// It failed or ran past its limit.
    Failed,
    /// Rho stopped during this turn. Should Rho continue it, it is under way
    /// again; any other turn of its session changes nothing.
    CutOff(TurnId),
}

impl RunTurn {
    fn is_done(&self) -> bool {
        *self == Self::Done
    }
}

impl LastRun {
    /// Whether its turn ended without finishing.
    pub(super) fn failed(&self) -> bool {
        match self.turn {
            RunTurn::Failed | RunTurn::CutOff(_) => true,
            RunTurn::UnderWay | RunTurn::Done => false,
        }
    }

    /// Whether the turn of `session` under way is the one that read it.
    pub(super) fn is_under_way_in(&self, session: &SessionId) -> bool {
        self.turn == RunTurn::UnderWay && self.session == *session
    }
}

/// A run a turn takes, as its model reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Run {
    pub(super) once: Option<String>,
    pub(super) name: String,
    /// Of its lines; empty for a trigger without `per_item`.
    pub(super) item: String,
    pub(super) prompt: String,
    pub(super) text: String,
    /// When the turn took it.
    pub(super) at: u64,
    /// When it was due, if that was more than [`LATE`] before.
    pub(super) due: Option<u64>,
    /// For one that gets a new session: that of the run before, if its turn
    /// did not finish.
    pub(super) unfinished: Option<SessionId>,
}
