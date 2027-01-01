//! Input requests: what a session's turn waits on a person for (#1660).
//!
//! A turn that needs a tool approval, a plan approval, or answers to a
//! question opens an [`InputRequest`] and its job waits in
//! [`super::JobState::WaitingForInput`]. Attached clients learn of it from a
//! [`super::SessionEvent::InputRequested`] event, or a client that attaches
//! later from [`super::SessionAttachResponse::inputs`], and may answer it
//! with [`SESSION_ANSWER`]. The first answer wins; every attached client then
//! sees [`super::SessionEvent::InputResolved`]. A client that detaches or
//! disconnects answers nothing: with nobody attached the request stays
//! open until someone answers it or the turn is cancelled.
//!
//! A request with an [`InputTimeout`] is the exception the user's config
//! allows: the daemon answers it itself at the deadline, unless a client
//! answers it first or holds it with [`SESSION_HOLD`], as a client does
//! once its user starts on the request.
//!
//! The other exception is a question, which an agent's connection may
//! answer: the session that started the asking session through session
//! control with [`SESSION_ANSWER_QUESTION`], and an agent outside any
//! session, as an MCP client of `rho mcp serve` is, with
//! [`SESSION_ANSWER_QUESTION_BY_AGENT`]. No agent ever answers an approval,
//! a plan approval, or a question only the user may answer, as an MCP
//! server's elicitation is: those wait for a person, and [`SESSION_ANSWER`]
//! stays a person's client's alone.

use std::{collections::BTreeMap, fmt, path::PathBuf};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{SessionId, ToolCallId};

/// Answer one of a session's open input requests.
pub const SESSION_ANSWER: &str = "rho/session/answer";

/// Answer a question a session asks, for the session that started it.
pub const SESSION_ANSWER_QUESTION: &str = "rho/session/answer_question";

/// Answer a question a session asks, for an agent outside any session.
pub const SESSION_ANSWER_QUESTION_BY_AGENT: &str = "rho/session/answer_question_by_agent";

/// Stop an open input request's timeout, so it waits for an answer.
pub const SESSION_HOLD: &str = "rho/session/hold";

/// Identifies one input request among its session's, for as long as the
/// daemon has the session loaded; for good, never given to another of the
/// session's requests, from a daemon with
/// [`super::DaemonFeature::UniqueInputIds`].
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(transparent)]
pub struct InputRequestId(pub u64);

impl fmt::Display for InputRequestId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}

/// One thing a turn waits on a person for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct InputRequest {
    pub id: InputRequestId,
    pub ask: Ask,
    /// The tool call that asks, when a tool call does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call: Option<ToolCallId>,
    /// When the daemon answers the request itself, if it will; absent once
    /// the request is held.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout: Option<InputTimeout>,
    /// Who waits on the answer; absent for the turn under way.
    #[serde(default, skip_serializing_if = "InputAsker::is_turn")]
    pub asker: InputAsker,
    /// The subagent that asks, when [`InputAsker::Subagent`] does; absent
    /// otherwise, and from a daemon that predates it. The request is still
    /// this session's, and [`SESSION_ANSWER`] answers it here.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): fold InputRequest.subagent into InputAsker::Subagent
    ///
    /// The end state is `InputAsker::Subagent(SubagentRef)`. [`InputAsker`]
    /// is a unit enum whose `Subagent` value older clients
    /// read as a bare string, so the run rides beside it until a major can
    /// give the variant data. Until then, read this field only when
    /// `asker` is [`InputAsker::Subagent`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subagent: Option<super::SubagentRef>,
    /// Whether the daemon gave this question to a session, which may answer
    /// it: set exactly when [`Self::held_by`] is, for clients that predate
    /// it. Absent from a daemon without [`super::DaemonFeature::ToldStarter`].
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): drop InputRequest.told_starter for held_by
    ///
    /// The end state is [`Self::held_by`] alone, which names the session
    /// that holds the question; this flag only says that one does.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub told_starter: bool,
    /// The session the daemon gave this question to, which may answer it
    /// ([`SESSION_ANSWER_QUESTION`]) and is woken with it: show it as
    /// asking that session rather than as needing the user, still
    /// answerable. First the session that started the asking one; a
    /// holder that reports to its own starter passes a question it leaves
    /// unanswered up to that starter as its turn ends. Once a turn of a
    /// holder that reports to no session ends with the question still open,
    /// or the holder is gone, the question is the person's: absent.
    /// [`super::SessionEvent::InputHolderChanged`] tells each move. Absent
    /// from a daemon without [`super::DaemonFeature::HeldQuestions`], which
    /// sets only [`Self::told_starter`]. Unrelated to holding a request's
    /// timeout ([`super::SESSION_HOLD`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held_by: Option<SessionId>,
}

impl InputRequest {
    /// Whether the request is a person's to answer, so a client asks for
    /// their attention: any but a question the daemon gave a session
    /// ([`Self::held_by`], or [`Self::told_starter`] from an older daemon).
    pub fn for_person(&self) -> bool {
        self.held_by.is_none() && !self.told_starter
    }

    /// Moves the question to `held_by`, a session, or the person, keeping
    /// [`Self::told_starter`] in step for clients that predate
    /// [`Self::held_by`].
    ///
    /// NEXT_MAJOR(rho-protocol): drop InputRequest.told_starter for held_by
    pub fn set_held_by(&mut self, held_by: Option<SessionId>) {
        self.told_starter = held_by.is_some();
        self.held_by = held_by;
    }
}

/// Who waits on an input request, which says what ends it unanswered.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum InputAsker {
    /// The session's turn under way: cancelling the turn withdraws the
    /// request.
    #[default]
    Turn,
    /// A subagent, which outlives the turn that started it. Cancelling the
    /// turn withdraws pending approvals but leaves questions open.
    Subagent,
    /// The session itself, asking without waiting: a session that reports
    /// to the session that started it asks, ends its turn, and takes the
    /// answer in a later turn, and Rho does what an [`Operation::Bot`]
    /// allowed. No turn waits on the request: only an answer, the timeout of
    /// a question with fallback answers, or the bot withdrawing what it asks
    /// ends it.
    /// The daemon keeps it across restarts.
    Session,
    /// A value a newer daemon sends that this crate does not know.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

impl InputAsker {
    fn is_turn(&self) -> bool {
        matches!(self, Self::Turn)
    }
}

/// An answer the daemon gives an input request at a deadline, unless a
/// client answers the request or holds it first. Only a question whose
/// agent offered fallback answers for every required question has one, and
/// none does in a session whose user set `[questionnaire] timeout_seconds`
/// to 0 (#1660). Show the user the answer, and the agent's assumption when
/// it gave one, with a countdown.
///
/// The clock starts once the request is the session's oldest open one, the
/// one clients show: a request queued behind another is [`Self::queued`]
/// until [`super::SessionEvent::InputTimeoutStarted`] gives its deadline.
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): mark InputTimeout #[non_exhaustive], so a field added in a minor breaks no struct literal
///
/// Its fields are public and it is not `#[non_exhaustive]`, so a Rust
/// client that builds one with a struct literal must name each field a
/// minor adds, as `assumption` and `queued` were.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct InputTimeout {
    /// Unix time, in milliseconds, when the daemon answers; while
    /// [`Self::queued`], only the earliest it could.
    pub deadline_ms: u64,
    /// Whether the clock waits to start, as it does while an older request
    /// of the session is open: count no time down until
    /// [`super::SessionEvent::InputTimeoutStarted`]. Absent once started,
    /// and from a daemon that predates it, whose clock always runs.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): make InputTimeout.deadline_ms an Option, absent while queued; drop queued
    ///
    /// Clients that predate `queued` count down to `deadline_ms`, so it
    /// stays filled with the earliest deadline, which under-reports the
    /// user's time rather than over-reporting it. Read the clock with
    /// [`Self::running_deadline_ms`] and apply the event with
    /// [`Self::start`], which keep their shape at the major.

    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub queued: bool,
    /// What the daemon answers with.
    pub answer: InputAnswer,
    /// One short line for the user: the agent's `assumption` when it
    /// gave one, and otherwise the daemon's summary of `answer`.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): drop InputTimeout.reason; clients read assumption
    ///
    /// Clients that predate `assumption` show this line, so it stays filled
    /// until a major. Clients that read `assumption` describe the answer
    /// themselves when it is absent, and need not compare the two.
    pub reason: String,
    /// What the agent assumed it would go with if nobody answers, in one
    /// short line for the user; absent when it gave no assumption, and from
    /// a daemon that predates it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assumption: Option<String>,
}

impl InputTimeout {
    /// When the daemon answers, Unix time in milliseconds, once the clock
    /// runs; `None` while [`Self::queued`].
    pub fn running_deadline_ms(&self) -> Option<u64> {
        (!self.queued).then_some(self.deadline_ms)
    }

    /// Applies [`super::SessionEvent::InputTimeoutStarted`]: the clock now
    /// runs to `deadline_ms`.
    pub fn start(&mut self, deadline_ms: u64) {
        self.deadline_ms = deadline_ms;
        self.queued = false;
    }
}

/// What an input request asks.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum Ask {
    /// May a tool use a capability? Answer [`InputAnswer::AllowOnce`],
    /// [`InputAnswer::AllowForSession`], or [`InputAnswer::Deny`].
    Approval(ApprovalAsk),
    /// May the session leave plan mode to carry out its plan? Answer
    /// [`InputAnswer::ApprovePlan`] or [`InputAnswer::KeepPlanning`].
    PlanApproval(PlanApprovalAsk),
    /// Questions for the user. Answer [`InputAnswer::Answers`],
    /// [`InputAnswer::Decline`], or [`InputAnswer::Dismiss`].
    Question(QuestionAsk),
    /// A secret an MCP server reads, for the user to type. Answer
    /// [`InputAnswer::Secret`] or [`InputAnswer::Decline`]. The daemon
    /// stores the value in its credential store, as `rho/mcp/secret/set`
    /// does; it never reaches the agent, the transcript, or other clients.
    /// Show the input masked. Only a person answers it.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): remove Ask::Secret, SecretAsk and SecretDestination; Ask::SessionSecret is the only secret ask.
    ///
    /// A daemon whose `request_secret` tool replaced `mcp_request_secret`
    /// no longer sends it; it stays so a client can still parse a daemon
    /// from before.
    Secret(SecretAsk),
    /// A secret the session's commands get as an environment variable, for
    /// the user to type. Answer [`InputAnswer::Secret`] or
    /// [`InputAnswer::Decline`]. The daemon never gives the value to the
    /// agent, the transcript, or other clients, and masks it in tool
    /// output, but the commands the session runs can use it or send it
    /// anywhere: show that scope with the ask. Show the input masked. Only
    /// a person answers it.
    SessionSecret(SessionSecretAsk),
    /// A value a newer daemon sends that this crate does not know; daemons
    /// never send it.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// A tool asks to use a capability its session's permission mode does not
/// grant on its own.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ApprovalAsk {
    /// Who asks.
    pub source: ApprovalSource,
    /// What it would do.
    pub operation: Operation,
    /// Why it asks: what the tool says it is for, or the policy's own reason.
    /// Empty when neither says.
    pub reason: String,
}

/// Who asks for a capability.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum ApprovalSource {
    /// One of Rho's own tools.
    BuiltInTool { name: String },
    /// A tool a host or integration provides, such as an MCP server's: a
    /// different trust boundary from Rho's own.
    HostTool { name: String },
    /// Rho itself, as when it builds a prompt.
    Rho,
    /// An agent on another runtime that runs the session's turns, such as
    /// Claude Code (`claude-cli`) or Antigravity (`antigravity`), asking
    /// before one of its own tools: a trust boundary Rho does not fence
    /// itself.
    ExternalAgent { runtime: String },
    /// A value a newer daemon sends that this crate does not know.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// What a capability would let a tool do.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum Operation {
    ReadPath {
        path: PathBuf,
        scope: PathScope,
    },
    WritePath {
        path: PathBuf,
        scope: PathScope,
    },
    DiscoverInstructions {
        path: PathBuf,
        scope: PathScope,
    },
    /// Run `program` with `args` in `cwd`. `shell_command` is the command
    /// line, when the program is a shell running one.
    RunProcess {
        program: PathBuf,
        args: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        shell_command: Option<String>,
        cwd: PathBuf,
    },
    /// Reach the network, at `url` when the tool names one.
    Network {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        url: Option<String>,
    },
    LoadSkill {
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<PathBuf>,
    },
    /// Act on another agent session: `session` is the session the tool
    /// acts on, absent for one it starts, `workspace` that session's
    /// workspace, and `text` what it sends. `new`, `prompt`,
    /// `steer` or `answer` without `text` starts neither a session nor a turn,
    /// such as pausing a trigger that sends there: the ask's `reason` says what
    /// is done.
    ControlSession {
        action: SessionControlAction,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session: Option<super::SessionId>,
        workspace: PathBuf,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
    },
    /// One of an [`ApprovalSource::ExternalAgent`]'s own tool calls, which
    /// the agent describes as `title`, such as a command line or the file
    /// an edit writes.
    AgentTool {
        title: String,
    },
    /// What the machine's bot asks for, of its person alone
    /// ([`InputAsker::Session`]). Rho keeps it and does just that itself
    /// once it is allowed, so no turn waits, and the request outlives a
    /// restart. The ask's `reason` says all of it in plain lines, for a
    /// client that doesn't know the kind. Answer [`InputAnswer::AllowOnce`]
    /// or [`InputAnswer::Deny`]; [`InputAnswer::AllowForSession`] is refused.
    Bot(super::BotApproval),
    /// A value a newer daemon sends that this crate does not know.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// What an [`Operation::ControlSession`] does to the session.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum SessionControlAction {
    /// Start a session with a first prompt.
    New,
    /// Start a session's next turn.
    Prompt,
    /// Give a running turn input for its next model request.
    Steer,
    /// Cancel the turn in progress.
    Cancel,
    /// Answer a question the session, one the caller started, asks
    /// ([`SESSION_ANSWER_QUESTION`]).
    Answer,
    /// Mark an inactive session under the caller as done.
    Done,
    /// A value a newer daemon sends that this crate does not know.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

impl SessionControlAction {
    /// The action as the wire names it; `unknown` for [`Self::Unknown`].
    pub fn as_str(self) -> &'static str {
        match self {
            Self::New => "new",
            Self::Prompt => "prompt",
            Self::Steer => "steer",
            Self::Cancel => "cancel",
            Self::Answer => "answer",
            Self::Done => "done",
            Self::Unknown => "unknown",
        }
    }
}

/// Where a path an operation names lies.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum PathScope {
    /// Under the session's workspace.
    Workspace,
    /// Under a directory the user added to the session, `root`.
    GrantedRoot { root: PathBuf },
    /// Anywhere: outside every root the session knows.
    Unrestricted,
    /// A value a newer daemon sends that this crate does not know.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// The agent asks the user for the secret `name` that MCP server `server`
/// reads, as its `env_from_secret` or `headers_from_secret` names it.
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): remove Ask::Secret, SecretAsk and SecretDestination; Ask::SessionSecret is the only secret ask.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SecretAsk {
    /// The server's identity in config.
    pub server: String,
    /// The variable or header the server reads it as.
    pub name: String,
    /// Why the agent asks, in its words; absent when it gave none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Where the secret goes, as config names the server now. The agent
    /// may have written that config, so show it with the ask: the person
    /// should know what receives what they type.
    pub destination: SecretDestination,
}

/// The agent asks the user for a secret that the commands its session runs
/// get as the environment variable `name`, until the turn that asked ends.
/// The agent refers to it by name: the daemon never gives it the value and
/// masks the value in tool output, though a command can still pass it on. Built with
/// [`SessionSecretAsk::new`], so a later minor can add an optional field.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionSecretAsk {
    /// The environment variable the session's commands read it as: ASCII
    /// letters, digits, and `_`, not starting with a digit.
    pub name: String,
    /// Why the agent asks, in its words; absent when it gave none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl SessionSecretAsk {
    /// Builds it from each of its fields.
    pub fn new(name: impl Into<String>, reason: Option<String>) -> Self {
        Self {
            name: name.into(),
            reason,
        }
    }
}

/// What receives a secret an MCP server reads.
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): remove Ask::Secret, SecretAsk and SecretDestination; Ask::SessionSecret is the only secret ask.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum SecretDestination {
    /// A stdio server: the process Rho starts with this command line, which
    /// reads the secret from its environment.
    Process { command: String, args: Vec<String> },
    /// A Streamable HTTP server: the secret goes as a header to `url`.
    Http { url: String },
    /// A value a newer daemon sends that this crate does not know.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// A secret's value in an answer. `Debug` shows `[redacted]` in its place,
/// so logging an answer never logs a secret.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(transparent)]
pub struct SecretValue(String);

impl SecretValue {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// The value itself, for the daemon to store.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for SecretValue {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("[redacted]")
    }
}

/// The session, in plan mode, asks to carry out its plan.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PlanApprovalAsk {
    /// The plan, as markdown.
    pub plan: String,
    /// The permission modes the session may carry the plan out in; an
    /// approval names one.
    pub modes: Vec<PermissionMode>,
}

/// A session's permission mode, as `/permissions` names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum PermissionMode {
    Bypass,
    Auto,
    AllowEdits,
    Plan,
    Supervised,
    /// A value a newer daemon sends that this crate does not know, or, in
    /// [`super::StartedSessionDefaults::permission_mode`], a saved choice
    /// the daemon could not read, as when a newer rho saved it.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// Questions the agent asks the user, answered together.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct QuestionAsk {
    pub title: String,
    /// Why the agent asks: the context a person, or the session that
    /// answers for one, needs to choose. Never blank: absent when the agent
    /// gave none, and from a daemon that predates it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub questions: Vec<Question>,
}

/// One question, with the choices it offers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Question {
    /// Names the question in an answer's `answers`.
    pub id: String,
    pub prompt: String,
    /// A short label for the question, such as a tab title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header: Option<String>,
    pub choices: Vec<Choice>,
    /// How many choices an answer may pick.
    pub selection: Selection,
    /// Whether an answer may give its own text instead of a choice.
    pub allow_other: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub help: Option<String>,
    /// The answer the agent suggests, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<DefaultAnswer>,
    /// Whether an answer must answer this question.
    pub required: bool,
}

/// How many choices a question's answer may pick.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Selection {
    One,
    Many,
    /// A value a newer daemon sends that this crate does not know.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// The answer the agent suggests for a question.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DefaultAnswer {
    /// What the answer would send: the value of each choice it names, or
    /// the agent's own text where it names none.
    pub values: Vec<String>,
    pub style: DefaultStyle,
}

/// How a client offers a question's suggested answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum DefaultStyle {
    /// Pre-select it.
    Selected,
    /// Only focus or mark it, so the user still picks it.
    Focused,
    /// A value a newer daemon sends that this crate does not know.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// One choice a question offers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Choice {
    /// What an answer sends when it picks this choice.
    pub value: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// How an input request closed, as [`super::SessionEvent::InputResolved`]
/// tells every attached client.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Resolution {
    /// A client answered it.
    Answered,
    /// The turn no longer waits for it, as when the turn was cancelled.
    Withdrawn,
    /// Nobody answered or held it by its timeout's deadline, so the daemon
    /// answered it with the timeout's answer.
    TimedOut,
    /// An answer through [`SESSION_ANSWER_QUESTION`] closed the question.
    /// Only a question closes this way. The daemon checked that the
    /// declared answering session started the asking one, but it does not
    /// prove who sent the answer. It names no session: the daemon accepts
    /// only the asker's parent, which a client already knows from
    /// [`super::JobSummary::parent`].
    AnsweredBySession,
    /// An answer through [`SESSION_ANSWER_QUESTION_BY_AGENT`] closed the
    /// question: an agent outside any session answered it, as an MCP client
    /// of `rho mcp serve` does. Only a question closes this way.
    AnsweredByAgent,
    /// A value a newer daemon sends that this crate does not know.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// Params of [`SESSION_ANSWER`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionAnswerParams {
    pub session: SessionId,
    pub request: InputRequestId,
    /// One of the answers the request's [`Ask`] lists.
    pub answer: InputAnswer,
}

/// What [`SESSION_ANSWER`]'s params carry: [`SessionAnswerParams`], flat,
/// and what that struct cannot take in a protocol minor. A client that
/// sends only [`SessionAnswerParams`] answers unchecked; one that sends
/// this type asks with [`super::SessionAnswerQueried`].
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): add fingerprint to SessionAnswerParams and remove SessionAnswerQuery, SessionAnswerQueried and Service::answer_session_query.
///
/// `SessionAnswerParams` has only public fields and is not
/// `#[non_exhaustive]`, so a field is a major change. Until then the schema
/// publishes [`SESSION_ANSWER`]'s params as this type.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionAnswerQuery {
    #[serde(flatten)]
    pub params: SessionAnswerParams,
    /// The fingerprint a push notification carried for the request
    /// ([`crate::PushContent::fingerprint`]), echoed as it came. The
    /// daemon refuses the answer as [`crate::ErrorCode::FingerprintMismatch`]
    /// when the open request asks something else, leaving that request
    /// open; a request no longer open is still
    /// [`crate::ErrorCode::InputNotOpen`]. Send it only on a connection
    /// whose hello named [`super::DaemonFeature::AnswerFingerprints`]: an
    /// earlier daemon ignores it and takes the answer unchecked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fingerprint: Option<crate::AskFingerprint>,
}

impl SessionAnswerQuery {
    /// `params`, unchecked.
    pub fn new(params: SessionAnswerParams) -> Self {
        Self {
            params,
            fingerprint: None,
        }
    }

    /// The answer, taken only while its request still asks what
    /// `fingerprint` names ([`Self::fingerprint`]).
    #[must_use]
    pub fn checked(self, fingerprint: crate::AskFingerprint) -> Self {
        Self {
            fingerprint: Some(fingerprint),
            ..self
        }
    }

    /// The answer as a service that does not check fingerprints serves it:
    /// its params, or [`crate::ErrorCode::InvalidParams`] when it carries a
    /// fingerprint, which such a service would otherwise ignore, taking
    /// the answer unchecked.
    pub(crate) fn params_alone(self) -> Result<SessionAnswerParams, crate::RpcError> {
        match self.fingerprint {
            None => Ok(self.params),
            Some(_) => Err(crate::RpcError::new(
                crate::ErrorCode::InvalidParams,
                "this daemon does not check an answer's fingerprint",
            )),
        }
    }
}

impl From<SessionAnswerParams> for SessionAnswerQuery {
    fn from(params: SessionAnswerParams) -> Self {
        Self::new(params)
    }
}

/// An answer to an input request. Each [`Ask`] lists the answers it takes;
/// any other is [`crate::ErrorCode::InvalidParams`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum InputAnswer {
    /// Approve this one use of the capability.
    AllowOnce,
    /// Approve this exact use for the rest of the session. For a subagent,
    /// only the asking run remembers the approval.
    AllowForSession,
    /// Refuse it; the tool learns `reason`, or that the user denied it.
    Deny {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    /// Leave plan mode and carry out the plan in `mode`, one of the
    /// request's `modes`. The model reads `feedback` with the approval.
    ApprovePlan {
        mode: PermissionMode,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        feedback: Option<String>,
    },
    /// Stay in plan mode. The model reads `feedback` as what to revise.
    KeepPlanning {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        feedback: Option<String>,
    },
    /// Answers keyed by question id: the values of the chosen choices, or
    /// the user's own text where a question allows it.
    Answers {
        answers: BTreeMap<String, Vec<String>>,
    },
    /// The value the user typed for an [`Ask::Secret`] or
    /// [`Ask::SessionSecret`]. Must not be empty.
    Secret { value: SecretValue },
    /// The user declined to answer the questions, or to give the secret.
    Decline,
    /// The user dismissed the questions without choosing.
    Dismiss,
}

/// Result of [`SESSION_ANSWER`]: the answer won, and the daemon handed it
/// to the turn. An answer that lost, to another client's or to the turn
/// withdrawing the request, is [`crate::ErrorCode::InputNotOpen`]. A turn
/// that stops waiting at the same moment, because it was cancelled or the
/// tool that asked gave up, ignores an answer that won.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionAnswerResponse {}

/// Params of [`SESSION_ANSWER_QUESTION`]: `by` answers question `request`
/// of `session`, a session `by` started.
///
/// The daemon answers only a question ([`Ask::Question`], a subagent's
/// included), only for the session whose job started `session`'s job
/// ([`super::JobSummary::parent`]), and only while that session's grant
/// has write access ([`super::GrantAccess::Write`]); it checks the
/// grant's access only, not its workspaces, since starting `session`
/// already took reaching its workspace. Anything else is refused: an
/// approval, a plan approval, or a question only the user may answer with
/// [`crate::ErrorCode::InvalidParams`], any other session with
/// [`crate::ErrorCode::InvalidParams`], and a request that is not open with
/// [`crate::ErrorCode::InputNotOpen`]. The first answer wins, whoever
/// sends it.
///
/// `by` is what the caller declares, as [`super::SessionNewParams::parent`]
/// and the connection's role are: the daemon checks it against its job
/// records, but cannot tell who sends it. A caller that lies about `by` can
/// answer or decline the open question of any session started through
/// session control, by naming that session's real parent: this is the
/// trust the daemon gives a connection's declared role. It never reaches an
/// approval, a plan approval, or a question only the user may answer, as
/// an MCP server's elicitation is. The method asks for no capability, so an
/// agent's connection may call it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionAnswerQuestionParams {
    pub session: SessionId,
    pub request: InputRequestId,
    pub answer: QuestionAnswer,
    /// The answering session, which started `session`.
    pub by: SessionId,
}

/// An answer to a question, as [`SESSION_ANSWER_QUESTION`] takes it: the
/// answers a question takes from [`InputAnswer`], and nothing an approval
/// takes. On the wire each is the same as its [`InputAnswer`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum QuestionAnswer {
    /// Answers keyed by question id, as [`InputAnswer::Answers`].
    Answers {
        answers: BTreeMap<String, Vec<String>>,
    },
    /// Decline to answer the questions, as [`InputAnswer::Decline`].
    Decline,
}

impl From<QuestionAnswer> for InputAnswer {
    fn from(answer: QuestionAnswer) -> Self {
        match answer {
            QuestionAnswer::Answers { answers } => Self::Answers { answers },
            QuestionAnswer::Decline => Self::Decline,
        }
    }
}

/// Result of [`SESSION_ANSWER_QUESTION`]: the answer won, and the daemon
/// handed it to whoever asked. Every attached client of the asking session
/// saw the request close as [`Resolution::AnsweredBySession`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionAnswerQuestionResponse {}

/// Params of [`SESSION_ANSWER_QUESTION_BY_AGENT`]: an agent outside any
/// session answers question `request` of `session`.
///
/// The daemon answers only a question ([`Ask::Question`], a subagent's
/// included), as [`SESSION_ANSWER_QUESTION`] does, but for no answering
/// session: whoever may drive `session` may answer it. The caller holds
/// itself to that, as it does for [`super::SESSION_PROMPT`] and
/// [`super::SESSION_STEER`]. Refused like [`SESSION_ANSWER_QUESTION`]: an approval, a plan
/// approval, or a question only the user may answer with
/// [`crate::ErrorCode::InvalidParams`], answers that do not fit the
/// questions with [`crate::ErrorCode::InvalidParams`], and a request that is
/// not open with [`crate::ErrorCode::InputNotOpen`]. The first answer wins,
/// whoever sends it. The method asks for no capability, so an agent's
/// connection may call it.
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): make SessionAnswerQuestionParams::by an `Option<SessionId>`, `None` for an agent outside any session, and remove SESSION_ANSWER_QUESTION_BY_AGENT with its params and response.
///
/// [`SessionAnswerQuestionParams`] has only public fields and is not
/// `#[non_exhaustive]`, so `by` cannot become optional in a minor. Until
/// then an answer with no answering session is this method.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionAnswerQuestionByAgentParams {
    pub session: SessionId,
    pub request: InputRequestId,
    pub answer: QuestionAnswer,
}

impl SessionAnswerQuestionByAgentParams {
    /// Builds it from each of its fields.
    pub fn new(session: SessionId, request: InputRequestId, answer: QuestionAnswer) -> Self {
        Self {
            session,
            request,
            answer,
        }
    }
}

/// Result of [`SESSION_ANSWER_QUESTION_BY_AGENT`]: the answer won, and the
/// daemon handed it to whoever asked. Every attached client of the asking
/// session saw the request close as [`Resolution::AnsweredByAgent`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionAnswerQuestionByAgentResponse {}

/// Params of [`SESSION_HOLD`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionHoldParams {
    pub session: SessionId,
    pub request: InputRequestId,
}

/// Result of [`SESSION_HOLD`]: the request no longer times out, and every
/// attached client saw [`super::SessionEvent::InputHeld`]. Holding a
/// request that has no timeout, or one already held, changes nothing. A
/// request that closed is [`crate::ErrorCode::InputNotOpen`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionHoldResponse {}

#[cfg(test)]
#[path = "input_tests.rs"]
mod tests;
