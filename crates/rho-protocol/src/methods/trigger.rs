//! `rho/triggers/*`: a trigger sends its prompt to a session on a clock or
//! when run by hand, with the new lines a check command printed, if it has
//! one. The daemon keeps them, and runs them with no client connected.

use std::path::PathBuf;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{JobState, PermissionMode, SessionId};

/// List every trigger, and follow them: from then on the connection hears
/// [`TRIGGERS_CHANGED`].
pub const TRIGGERS_LIST: &str = "rho/triggers/list";

/// Add a trigger, or change the one of its name. A new check runs once
/// first: one that fails is refused, and what it printed counts as seen.
pub const TRIGGERS_SAVE: &str = "rho/triggers/save";

/// Remove a trigger. A turn it started goes on.
pub const TRIGGERS_REMOVE: &str = "rho/triggers/remove";

/// Pause a trigger, or resume it. A paused one still runs by hand.
pub const TRIGGERS_PAUSE: &str = "rho/triggers/pause";

/// Run a trigger now.
pub const TRIGGERS_RUN: &str = "rho/triggers/run";

/// The triggers changed: sent, whole, to each connection that read them
/// with [`TRIGGERS_LIST`].
pub const TRIGGERS_CHANGED: &str = "rho/triggers/changed";

/// A trigger, as a person or an agent set it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct Trigger {
    /// Names it, once on the machine.
    pub name: String,
    pub prompt: String,
    /// When it runs by itself; absent for one that runs only by hand.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when: Option<TriggerTime>,
    /// A shell command run first. The lines it did not print before go with
    /// the prompt; with none, nothing is sent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<String>,
    pub target: TriggerTarget,
    /// Whether each item keeps one session, which gets every line of that item.
    /// A line's item is its first word. Only for a
    /// [`TriggerTarget::Workspace`], and with [`Self::when`] only beside a
    /// [`Self::check`]. A daemon that does not name
    /// [`super::DaemonFeature::TriggerPerItem`] ignores it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub per_item: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub paused: bool,
    /// The most it runs in 24 hours, from 1 to 1440; absent for the normal
    /// 50. Only a person sets it: a save that names a
    /// [`TriggersSaveParams::session`] and this is refused, and one without
    /// this puts the trigger back to the normal limit. A daemon that does
    /// not name [`super::DaemonFeature::TriggerDailyLimit`] ignores it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub daily_limit: Option<u32>,
    /// The agent its new sessions run as; absent for the default one. Like
    /// [`Self::permission_mode`], only for a [`TriggerTarget::Workspace`]: a
    /// save with either and another target is refused. A daemon that does not
    /// name [`super::DaemonFeature::TriggerAgentAndMode`] ignores both.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// The mode its new sessions open in; absent for the one any new session
    /// there gets. A save that names a [`TriggersSaveParams::session`] and a
    /// mode more permissive than that session's is refused. A saved one that
    /// the daemon does not know counts as the strictest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_mode: Option<PermissionMode>,
}

impl Trigger {
    /// A trigger that runs only by hand, with no check, the normal limit, and
    /// the default agent and mode, until those are set.
    pub fn new(name: impl Into<String>, prompt: impl Into<String>, target: TriggerTarget) -> Self {
        Self {
            name: name.into(),
            prompt: prompt.into(),
            when: None,
            check: None,
            target,
            per_item: false,
            paused: false,
            daily_limit: None,
            agent: None,
            permission_mode: None,
        }
    }
}

/// When a trigger runs by itself. Protocol minors may add kinds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum TriggerTime {
    /// At least a minute.
    Every { seconds: u64 },
    /// Once a day at this time of the machine's, as `09:00`.
    Daily { at: String },
    /// One delivery at a given time or on the first nonempty successful check.
    /// Requires [`super::DaemonFeature::TriggerOnce`].
    Once {
        /// Unix seconds. Without an interval this is the delivery time;
        /// with one it is the first check. Omit to check at setup.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        at: Option<u64>,
        /// Required with a check, absent otherwise.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        every_seconds: Option<u64>,
    },
    /// A kind a newer daemon sends.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// Where a trigger's prompt goes. Protocol minors may add kinds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum TriggerTarget {
    /// This session, each time.
    Session { session: SessionId },
    /// A new session in this folder, each time.
    Workspace { path: PathBuf },
    /// A kind a newer daemon sends.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// A trigger, and where it stands.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ListedTrigger {
    pub trigger: Trigger,
    /// When it next runs by itself, in Unix seconds; absent for one that is
    /// paused or runs only by hand.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_run: Option<u64>,
    /// The last run a session took; with [`Trigger::per_item`], that of the
    /// session that most needs a look.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_run: Option<TriggerRun>,
    /// What keeps it from running, or kept its last run from a session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held: Option<TriggerHold>,
    /// The session whose agent added it; absent for a person's, and for one
    /// a daemon before this field lists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub added_by: Option<SessionId>,
    /// The last run whose turn failed, for a day, also when a later one went
    /// well.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_failure: Option<TriggerFailure>,
    /// What its items have; absent without [`Trigger::per_item`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub items: Option<TriggerItems>,
}

impl ListedTrigger {
    /// Builds a person's, none of whose runs failed, from each of its other
    /// fields.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): take `added_by`, `last_failure` and `items` in ListedTrigger::new and remove ListedTrigger::added_by, ListedTrigger::last_failure and ListedTrigger::per_item.
    pub fn new(
        trigger: Trigger,
        next_run: Option<u64>,
        last_run: Option<TriggerRun>,
        held: Option<TriggerHold>,
    ) -> Self {
        Self {
            trigger,
            next_run,
            last_run,
            held,
            added_by: None,
            last_failure: None,
            items: None,
        }
    }

    /// This, added by the agent of `session`, or by a person.
    #[must_use]
    pub fn added_by(self, session: Option<SessionId>) -> Self {
        Self {
            added_by: session,
            ..self
        }
    }

    /// This, with the last run whose turn failed, if one did.
    #[must_use]
    pub fn last_failure(self, failure: Option<TriggerFailure>) -> Self {
        Self {
            last_failure: failure,
            ..self
        }
    }

    /// This, with what its items have.
    #[must_use]
    pub fn per_item(self, items: TriggerItems) -> Self {
        Self {
            items: Some(items),
            ..self
        }
    }
}

/// What the items of a trigger with [`Trigger::per_item`] have.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct TriggerItems {
    /// How many there are.
    pub total: u32,
    /// The last few that started a run, by name, the latest first.
    pub latest: Vec<String>,
    /// How many of their sessions wait for a person.
    pub need_you: u32,
    /// How many new lines of the last check wait for room: for the daily
    /// limit, for an item's session to end its work, or for lines that wait to
    /// be read. A later check brings them if it still prints them.
    pub waiting_lines: u32,
}

impl TriggerItems {
    /// Builds it from each of its fields.
    pub fn new(total: u32, latest: Vec<String>, need_you: u32, waiting_lines: u32) -> Self {
        Self {
            total,
            latest,
            need_you,
            waiting_lines,
        }
    }
}

/// A run of a trigger whose turn did not finish: it failed, ran past its
/// limit, or Rho stopped during it. One that Rho continues after a restart ends
/// as the continuation does.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct TriggerFailure {
    /// When the run started, in Unix seconds, as in [`TriggerRun::at`].
    pub at: u64,
    pub session: SessionId,
}

impl TriggerFailure {
    /// Builds it from each of its fields.
    pub fn new(at: u64, session: SessionId) -> Self {
        Self { at, session }
    }
}

/// A run of a trigger that a session took.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct TriggerRun {
    /// When, in Unix seconds.
    pub at: u64,
    /// When it was due, in Unix seconds, if it ran late: Rho was off, or its
    /// session busy. Absent for one that was on time or run by hand.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due: Option<u64>,
    pub session: SessionId,
    /// How that session's last turn stands now:
    /// [`JobState::WaitingForInput`] while it waits for a person.
    pub state: JobState,
    /// The permission mode its trigger's limit put that session in, while the
    /// session waits there for a person to approve something: it is no more
    /// permissive than the session whose agent added the trigger was. Absent
    /// otherwise, as when the session waits for the answer to a question or a
    /// person raised its mode, and from a daemon before this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode_limit: Option<PermissionMode>,
}

impl TriggerRun {
    /// Builds it from each of its other fields, with no `mode_limit`.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): take `mode_limit` in TriggerRun::new.
    pub fn new(at: u64, due: Option<u64>, session: SessionId, state: JobState) -> Self {
        Self {
            at,
            due,
            session,
            state,
            mode_limit: None,
        }
    }
}

/// What keeps a trigger from running. Protocol minors may add kinds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum TriggerHold {
    /// A run waits for its session to finish the turn under way, which may
    /// itself wait for a person ([`TriggerRun::state`]).
    Waiting,
    /// Its check failed, so it sent nothing. It runs again when next due.
    CheckFailed { message: String },
    /// It reached its limit of runs in 24 hours.
    Limit {
        /// When it may run again, in Unix seconds.
        until: u64,
    },
    /// Its session could not be opened. The run waits for it.
    NotOpened { message: String },
    /// A kind a newer daemon sends.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// Params of [`TRIGGERS_LIST`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct TriggersListParams {}

/// Every trigger, by name: the result of [`TRIGGERS_LIST`] and the params
/// of [`TRIGGERS_CHANGED`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct TriggerList {
    pub triggers: Vec<ListedTrigger>,
}

impl TriggerList {
    /// Builds it from each of its fields.
    pub fn new(triggers: Vec<ListedTrigger>) -> Self {
        Self { triggers }
    }
}

/// Params of [`TRIGGERS_SAVE`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct TriggersSaveParams {
    pub trigger: Trigger,
    /// The session whose agent asks, as the `RHO_SESSION_ID` its commands
    /// run with names it: the daemon holds the request to what that agent
    /// may do, and refuses a session it does not know. Absent, a person
    /// asks. An earlier daemon ignores it and takes a person to ask.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionId>,
}

impl TriggersSaveParams {
    /// A person's request.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): take `session` in TriggersSaveParams::new and remove TriggersSaveParams::asked_by.
    pub fn new(trigger: Trigger) -> Self {
        Self {
            trigger,
            session: None,
        }
    }

    /// This, asked by the agent of `session`, or by a person.
    #[must_use]
    pub fn asked_by(self, session: Option<SessionId>) -> Self {
        Self { session, ..self }
    }
}

/// Result of [`TRIGGERS_SAVE`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct TriggersSaveResponse {
    /// What the check printed, when it ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub printed: Option<String>,
}

impl TriggersSaveResponse {
    /// Builds it from each of its fields.
    pub fn new(printed: Option<String>) -> Self {
        Self { printed }
    }
}

/// Params of [`TRIGGERS_REMOVE`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct TriggersRemoveParams {
    pub name: String,
}

impl TriggersRemoveParams {
    /// Builds it from each of its fields.
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into() }
    }
}

/// Result of [`TRIGGERS_REMOVE`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct TriggersRemoveResponse {}

/// Params of [`TRIGGERS_PAUSE`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct TriggersPauseParams {
    pub name: String,
    /// Whether it is paused from now on.
    pub paused: bool,
    /// The session whose agent asks, as [`TriggersSaveParams::session`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionId>,
}

impl TriggersPauseParams {
    /// A person's request.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): take `session` in TriggersPauseParams::new and remove TriggersPauseParams::asked_by.
    pub fn new(name: impl Into<String>, paused: bool) -> Self {
        Self {
            name: name.into(),
            paused,
            session: None,
        }
    }

    /// This, asked by the agent of `session`, or by a person.
    #[must_use]
    pub fn asked_by(self, session: Option<SessionId>) -> Self {
        Self { session, ..self }
    }
}

/// Result of [`TRIGGERS_PAUSE`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct TriggersPauseResponse {}

/// Params of [`TRIGGERS_RUN`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct TriggersRunParams {
    pub name: String,
    /// Goes with the prompt in place of what the check prints, which then
    /// does not run. With [`Trigger::per_item`], all of it is sent or the run
    /// is refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

impl TriggersRunParams {
    /// Builds it from each of its fields.
    pub fn new(name: impl Into<String>, text: Option<String>) -> Self {
        Self {
            name: name.into(),
            text,
        }
    }
}

/// Result of [`TRIGGERS_RUN`], for the first new line with
/// [`Trigger::per_item`]. Protocol minors may add kinds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum TriggerRunAnswer {
    /// The run is on its way to this session, which is free to take it.
    Started { session: SessionId },
    /// The run waits: for this session, whose turn under way it follows or
    /// which is yet to be opened, or without one for a new session.
    Waiting {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session: Option<SessionId>,
    },
    /// The check printed nothing new, so nothing was sent.
    NothingNew,
    /// A kind a newer daemon sends.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}
