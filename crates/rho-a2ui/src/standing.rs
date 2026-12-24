//! The words an `Items` has for its items: how one stands, how bad it is,
//! and who has it. Every client groups, orders and names by them.

/// How an item is, the most pressing first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum State {
    /// It failed.
    Failed,
    /// It waits for a person: an approval or an answer.
    NeedsYou,
    /// Someone switched it off.
    Disabled,
    /// It runs now.
    Running,
    /// It was stopped before it ended.
    Cancelled,
    /// It waits for its turn, a time or a machine.
    Waiting,
    /// Something before it holds it up.
    Blocked,
    /// The data doesn't say, or says a word that isn't known here.
    Unknown,
    /// It was left out on purpose.
    Skipped,
    /// It passed or is done.
    Passed,
}

impl State {
    /// Every state, the most pressing first.
    pub const ALL: [Self; 10] = [
        Self::Failed,
        Self::NeedsYou,
        Self::Disabled,
        Self::Running,
        Self::Cancelled,
        Self::Waiting,
        Self::Blocked,
        Self::Unknown,
        Self::Skipped,
        Self::Passed,
    ];

    /// The state `word` names, or [`State::Unknown`].
    #[must_use]
    pub fn read(word: &str) -> Self {
        Self::known(word).unwrap_or(Self::Unknown)
    }

    pub(crate) fn known(word: &str) -> Option<Self> {
        Some(match normal(word).as_str() {
            "failed" | "failure" | "error" => Self::Failed,
            "needs you" | "approval" => Self::NeedsYou,
            "disabled" | "off" => Self::Disabled,
            "running" | "working" | "in progress" => Self::Running,
            "cancelled" | "canceled" => Self::Cancelled,
            "waiting" | "queued" | "held" | "pending" => Self::Waiting,
            "blocked" => Self::Blocked,
            "unknown" => Self::Unknown,
            "skipped" => Self::Skipped,
            "passed" | "done" | "success" | "succeeded" | "completed" => Self::Passed,
            _ => return None,
        })
    }

    /// Its word, as it follows a name: `Beta failed`.
    #[must_use]
    pub fn word(self) -> &'static str {
        match self {
            Self::Failed => "failed",
            Self::NeedsYou => "needs you",
            Self::Disabled => "off",
            Self::Running => "running",
            Self::Cancelled => "cancelled",
            Self::Waiting => "waiting",
            Self::Blocked => "blocked",
            Self::Unknown => "unknown",
            Self::Skipped => "skipped",
            Self::Passed => "passed",
        }
    }
}

/// Which group a thing is in, first to last. It is in one only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Standing {
    /// It waits for the person: it asks something, needs an approval, or
    /// failed and nobody is on it.
    NeedsYou,
    /// It failed and an agent is on it.
    BeingFixed,
    /// Someone switched it off.
    Off,
    /// It runs now.
    Moving,
    /// It will go on without the person.
    Waiting,
    /// Nothing is left to do.
    Done,
}

impl Standing {
    /// Every group, first to last.
    pub const ALL: [Self; 6] = [
        Self::NeedsYou,
        Self::BeingFixed,
        Self::Off,
        Self::Moving,
        Self::Waiting,
        Self::Done,
    ];

    /// The group of a thing in `state` that `agent` is on.
    #[must_use]
    pub fn of(state: State, agent: Option<AgentState>) -> Self {
        let working = agent == Some(AgentState::Working);
        match state {
            _ if agent == Some(AgentState::NeedsYou) => Self::NeedsYou,
            State::NeedsYou => Self::NeedsYou,
            State::Failed if working => Self::BeingFixed,
            State::Failed => Self::NeedsYou,
            State::Disabled => Self::Off,
            State::Running => Self::Moving,
            State::Unknown if working => Self::Moving,
            State::Waiting | State::Blocked | State::Unknown => Self::Waiting,
            State::Cancelled | State::Skipped | State::Passed => Self::Done,
        }
    }

    /// Its name, for a heading or a count.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::NeedsYou => "Needs you",
            Self::BeingFixed => "Being fixed",
            Self::Off => "Switched off",
            Self::Moving => "Moving",
            Self::Waiting => "Waiting",
            Self::Done => "Done",
        }
    }
}

/// How bad an item is, the worst first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Level {
    /// `critical`.
    Critical,
    /// `high`.
    High,
    /// `medium`.
    Medium,
    /// `low`.
    Low,
}

impl Level {
    /// Every level, the worst first.
    pub const ALL: [Self; 4] = [Self::Critical, Self::High, Self::Medium, Self::Low];

    /// The level `word` names, if it is one.
    #[must_use]
    pub fn read(word: &str) -> Option<Self> {
        let word = normal(word);
        Self::ALL
            .into_iter()
            .find(|level| level.label().eq_ignore_ascii_case(&word))
    }

    /// Its name.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Critical => "Critical",
            Self::High => "High",
            Self::Medium => "Medium",
            Self::Low => "Low",
        }
    }
}

/// The agent on an item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Agent {
    /// Its session.
    pub id: String,
    /// How it is.
    pub state: AgentState,
}

/// How the agent on a thing is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AgentState {
    /// It asks the person something.
    NeedsYou,
    /// It is on it, or about to be.
    Working,
    /// It stopped, and the thing is the person's again.
    Ended,
}

impl AgentState {
    /// The state `word` names. Any word that is neither a question nor an
    /// end means the agent still has the thing.
    #[must_use]
    pub fn read(word: &str) -> Self {
        match normal(word).as_str() {
            "needs you" | "needs input" | "waiting for input" => Self::NeedsYou,
            "done" | "completed" | "ended" | "finished" | "failed" | "cancelled" | "canceled"
            | "timed out" | "interrupted" | "idle" | "stopped" => Self::Ended,
            _ => Self::Working,
        }
    }
}

/// `word` in lower case, with spaces for `_` and `-`.
fn normal(word: &str) -> String {
    word.trim().to_lowercase().replace(['_', '-'], " ")
}
