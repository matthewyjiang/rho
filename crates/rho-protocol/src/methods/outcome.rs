//! How a turn ended (#1669), as [`super::SessionEvent::TurnEnded`] tells
//! every attached client once, before the [`super::SessionEvent::State`]
//! that records the job's end.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// How a turn ended.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum TurnOutcome {
    /// The turn gave its final answer: the model's, or a host command's
    /// result (`stop` is [`AnswerStop::Command`]). `text` is the answer
    /// whole. Unless `stop` is `command`, it is as the turn saved it, which
    /// a client that missed chunks or saw a provider retry restart a reply
    /// can show instead of what it gathered.
    Answered { text: String, stop: AnswerStop },
    /// The turn used its model-step limit before the model answered; `text`
    /// is the reply text of its last step, possibly empty.
    MaxSteps { text: String },
    /// A client cancelled it.
    Cancelled,
    /// The daemon cancelled it at the time limit its prompt set,
    /// [`super::SessionPromptParams::timeout_ms`], repeated here.
    TimedOut { timeout_ms: u64 },
    /// It failed.
    Failed { error: TurnError },
    /// A value a newer daemon sends that this crate does not know.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// Why the turn stopped at its final answer. A daemon that does not know
/// why, as for a reason a newer SDK adds, sends `unknown`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum AnswerStop {
    /// It finished its answer.
    EndTurn,
    /// The provider cut the answer off at its output token limit.
    MaxTokens,
    /// The model refused.
    Refusal,
    /// No model ran: a host command, such as `/compact` or `/workflow:`,
    /// answered with its result, or a T3 wake turn relayed what woke it. The
    /// turn showed `text` as an agent message, which a replay of the session
    /// need not hold, so a client does not reconcile its chunks with it.
    Command,
    /// A value a newer daemon sends that this crate does not know.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// Why a turn failed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TurnError {
    pub kind: TurnErrorKind,
    /// What went wrong, for a person. An authentication failure names only
    /// the provider and auth and how to log in, never the provider's own
    /// text, which may echo credentials.
    pub message: String,
}

/// What kind of failure ended a turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum TurnErrorKind {
    /// The provider rejected the credentials, or there were none.
    Authentication,
    /// The provider failed the request.
    Provider,
    /// A tool's host failed, not just one tool call.
    ToolHost,
    /// The session's config cannot run, such as a model the provider does
    /// not offer.
    Configuration,
    /// The agent of another runtime that runs the session could not bring
    /// back its conversation, which it keeps itself: it could not reopen
    /// its own session (`session/resume` or `session/load`), as when its
    /// copy was cleaned up or is on another machine. The turn's prompt never reached the agent.
    /// A later turn tries to resume again, which fails the same way unless
    /// the agent's copy comes back, so a client offers to start a new
    /// session on the same runtime and workspace; the transcript stays to
    /// read.
    ConversationNotRestored,
    /// Anything else.
    Other,
    /// A value a newer daemon sends that this crate does not know.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// How a turn of a saved conversation ended
/// ([`super::SessionEvent::PastTurnEnd`]): its [`TurnOutcome`] by name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum PastEnd {
    /// It answered.
    Answered,
    /// The model refused.
    Refused,
    /// The provider cut the answer off at its output token limit.
    TokenLimit,
    /// It used its model-step limit before the model answered.
    StepLimit,
    /// Someone stopped it, or the daemon stopped under it.
    Stopped,
    /// The daemon cancelled it at its prompt's time limit.
    TimedOut,
    /// It failed.
    Failed,
    /// A value a newer daemon sends that this crate does not know.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}
