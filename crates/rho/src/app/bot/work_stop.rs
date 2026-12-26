//! Why work of the bot ended without an answer, as far as a channel may know.

use serde::{Deserialize, Serialize};

/// What kind of end it was. Others read what the channel's session makes of
/// it, so it holds no words of the work's session, of an error, or of a
/// provider: those are for the bot's person alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum WorkStop {
    /// It never began.
    NotStarted,
    Cancelled,
    TimedOut,
    /// It used up its model steps.
    StepLimit,
    /// Its last message was cut off.
    OutputLimit,
    Refused,
    /// It ran to its end and said nothing.
    NoAnswer,
    /// The provider took no credentials, or there were none.
    SignIn,
    Provider,
    Configuration,
    /// It failed in another way.
    Failed,
    /// Rho ended before the work did, or before it could tell.
    Interrupted,
    /// Nothing says how, or a newer Rho saved a kind this one doesn't know.
    #[serde(other)]
    Unknown,
}

impl WorkStop {
    /// What the channel's session reads of it.
    pub(crate) fn reason(self) -> &'static str {
        match self {
            Self::NotStarted => "It never began, so nothing was done.",
            Self::Cancelled => {
                "It was cancelled, by someone or because too many of its steps were denied. If it had started workflows or other sessions, those may still run: say so, and don't say that everything stopped."
            }
            Self::TimedOut => "It reached its time limit.",
            Self::StepLimit => "It used up its model steps. A smaller task may fit.",
            Self::OutputLimit => {
                "Its last message was cut off at the model's output limit. A smaller task may fit."
            }
            Self::Refused => "The model refused to go on.",
            Self::NoAnswer => "It ended without a last message, so nothing says what it did.",
            Self::SignIn => {
                "It failed: the model's provider needs a new sign-in, which only your owner can do."
            }
            Self::Provider => {
                "It failed: the model's provider didn't complete a request."
            }
            Self::Configuration => {
                "It failed: its settings, such as its model, can't run. Only your owner can change them."
            }
            Self::Failed => "It failed. What went wrong isn't told here.",
            Self::Interrupted => "Rho stopped or restarted before the work's end was known.",
            Self::Unknown => "Rho can't tell whether it failed or was stopped.",
        }
    }
}
