//! A run of one trigger, from when it is due until a turn read it.

use rho_protocol::SessionId;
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
    /// Where it is. After a restart it waits again.
    #[serde(skip)]
    place: Place,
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
    /// A turn has this much of its text, and is about to read it.
    Taken { bytes: usize },
    /// Its session could not be opened, and why. The next run opens it
    /// again, and one that someone opens meanwhile takes it.
    Failed(String),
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
            place: Place::Waiting,
        }
    }

    /// Another run joins this one. While a turn has this one, a run without
    /// text is no news: the prompt is about to be read.
    pub(super) fn join(&mut self, text: &str) {
        self.text.push_str(text);
        if self.is_held() {
            if self.place == Place::GivenUp {
                self.tries = 0;
            }
            self.place = Place::Waiting;
        }
    }

    /// Whether nothing happens with it by itself, until another run starts
    /// it again.
    pub(super) fn is_held(&self) -> bool {
        match self.place {
            Place::Waiting | Place::Opening | Place::Taken { .. } => false,
            Place::Opened | Place::Failed(_) | Place::GivenUp => true,
        }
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
    pub(super) fn opening(&mut self) {
        self.tries += 1;
        if self.place == Place::Waiting {
            self.place = Place::Opening;
        }
    }

    /// What came of opening its session, whose turn may have taken the run
    /// before this was heard.
    pub(super) fn opened(&mut self, opened: Opened) {
        self.tries = self.tries.saturating_sub(1);
        let place = match opened {
            Opened::Session(session) => {
                self.session = Some(session);
                Place::Opened
            }
            Opened::Failed(why) => Place::Failed(why),
            Opened::Busy => return,
        };
        if self.place == Place::Opening {
            self.place = place;
        }
    }

    /// Its session, busy before, is to be opened again.
    pub(super) fn retry(&mut self) {
        if self.place == Place::Opening {
            self.place = Place::Waiting;
        }
    }

    /// `session` was deleted, or left before it saved anything. A run opened
    /// for it alone gets another with the next run, not at once: what made
    /// this one leave may do so again.
    pub(super) fn forget(&mut self, session: &SessionId) {
        if self.session.as_ref() == Some(session) {
            self.session = None;
            if self.place == Place::Opened {
                self.place = Place::Failed("its session closed before it read this run".into());
            }
        }
    }

    /// Its text, for a turn that is about to read it.
    pub(super) fn take(&mut self) -> String {
        self.tries += 1;
        self.place = Place::Taken {
            bytes: self.text.len(),
        };
        self.text.clone()
    }

    /// The turn that had it ended without reading it. One that came since,
    /// for a trigger added anew meanwhile, is not that turn's.
    pub(super) fn give_back(&mut self) {
        if let Place::Taken { .. } = self.place {
            self.tries = self.tries.saturating_sub(1);
            self.place = Place::Opened;
        }
    }

    /// The turn that had it read it: what is left is what came since.
    pub(super) fn read(mut self) -> Option<Self> {
        let Place::Taken { bytes } = self.place else {
            return Some(self);
        };
        let rest = self.text.split_off(bytes);
        (!rest.is_empty()).then(|| Self::new(rest, None))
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

/// The last run a turn read.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct LastRun {
    pub(super) at: u64,
    /// When it was due, if it was late.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) due: Option<u64>,
    pub(super) session: SessionId,
}

/// A run a turn takes, as its model reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Run {
    pub(super) name: String,
    pub(super) prompt: String,
    pub(super) text: String,
    /// When the turn took it.
    pub(super) at: u64,
    /// When it was due, if that was more than [`LATE`] before.
    pub(super) due: Option<u64>,
}
