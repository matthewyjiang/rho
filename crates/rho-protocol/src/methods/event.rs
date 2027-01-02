//! Session events: what an attached client sees of a session (#1657).
//!
//! The daemon sends each one in a [`super::SESSION_EVENT`] notification. They
//! mirror ACP's `session/update`, so an adapter maps them field for field.
//! Enums that a protocol minor may grow read unknown values as `Unknown`.

use std::{fmt, path::PathBuf};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{InputRequest, InputRequestId, JobState, Resolution};

/// Declares a transparent string id with `new`, `as_str`, and `Display`,
/// like [`super::SessionId`].
macro_rules! string_id {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema)]
        #[serde(transparent)]
        pub struct $name(String);

        impl $name {
            pub fn new(id: impl Into<String>) -> Self {
                Self(id.into())
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str(&self.0)
            }
        }
    };
}

string_id! {
    /// Identifies one message in a session's event stream: chunks with the
    /// same id extend one message.
    MessageId
}

string_id! {
    /// Identifies one tool call; every [`ToolCallUpdate`] with the same id
    /// updates that call.
    ToolCallId
}

string_id! {
    /// Names one deferred tool output item of a session's conversation
    /// ([`super::DeferredItem::item`]) for [`super::SESSION_TOOL_OUTPUT`].
    /// Opaque: the daemon makes it. Equal refs name the same item, and an
    /// item the session's saved conversation keeps has the same ref on
    /// every replay, so a client keeps what it fetched across a reattach;
    /// refs have no order.
    ///
    /// A ref to an item the saved conversation keeps stays good while the
    /// conversation holds its call, a ref a live event carried before the
    /// call's turn saved included: across the daemon unloading and
    /// reloading the session, restarting, and an attach resuming after an
    /// entry. A ref to an item it does not keep, such as a `diff`'s whole
    /// files, which only live events show, stays good while the session's
    /// stream still buffers the event that carried it.
    ToolOutputRef
}

string_id! {
    /// Identifies one context compaction; every [`SessionEvent::Compaction`]
    /// with the same id reports on it.
    CompactionId
}

string_id! {
    /// Identifies one accepted steer ([`super::SESSION_STEER`]): the
    /// [`SessionEvent::UserMessage`] it applies as and its
    /// [`SessionEvent::SteeringDelivered`] carry it, and
    /// [`super::SESSION_UNSTEER`] withdraws the steer by it.
    SteerId
}

string_id! {
    /// Identifies one turn of a session: what a prompt starts, from the
    /// job leaving rest until it rests again. [`super::SESSION_PROMPT`]
    /// answers with it, and [`SessionEvent::State`],
    /// [`SessionEvent::TurnEnded`], and
    /// [`super::SessionAttachResponse::turn`] carry it, so a client tells
    /// its own turn from another client's by id. The daemon keeps a
    /// session's last turn's id with the session's job, so it names the
    /// same turn after a restart.
    TurnId
}

string_id! {
    /// A client's own name for one prompt, which makes sending it again
    /// safe ([`super::SessionPromptParams::idempotency_key`]). Any
    /// non-empty string the client will not reuse for another prompt of
    /// the session, such as a UUID.
    IdempotencyKey
}

string_id! {
    /// One loaded session's event stream. A new daemon, or a reload, starts
    /// a new stream.
    StreamId
}

/// Position in a stream: the number of live events sent before and
/// including this one, from 1. `Seq(0)` is not a position: a reset's
/// transcript events carry it (see [`super::SessionEventParams::seq`]), and
/// a cursor at 0 always resets.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(transparent)]
pub struct Seq(pub u64);

/// Where a client is in a session's stream; send it back to resume.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Cursor {
    pub stream: StreamId,
    pub seq: Seq,
}

/// How far a keep-warm has come since the session's last model request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CacheWarmProgress {
    /// Pings sent since that request.
    pub pings: u32,
    /// The most the daemon sends before it lets the cache expire.
    pub max_pings: u32,
}

/// Whether a session is settled, as [`SessionEvent::Activity`] reports it.
/// Protocol minors may add values.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum SessionActivity {
    /// A turn is under way, or the daemon or the session's host will start
    /// one for work the session waits on.
    Active,
    /// No turn is under way, and nothing will start one but a prompt.
    Settled,
    /// A value a newer daemon sends that this crate does not know; daemons
    /// never send it.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

impl SessionActivity {
    /// Whether the session is settled. A value this crate does not know
    /// counts as active, so unknown activity never looks finished.
    pub fn is_settled(self) -> bool {
        match self {
            Self::Settled => true,
            Self::Active | Self::Unknown => false,
        }
    }
}

/// One thing that happened in a session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum SessionEvent {
    /// The session's job changed state: a turn started (`running`), waits
    /// for input, or ended. An ended turn's [`Self::TurnEnded`] comes first.
    State {
        state: JobState,
        /// The turn the state is of: the one under way, or the one that
        /// ended. Absent only while the session has run no turn.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        turn: Option<TurnId>,
    },
    /// A user message, whole. Who wrote it, when the person did not, rides
    /// beside it ([`super::SessionEventParams::origin`]).
    UserMessage {
        message: MessageId,
        content: Vec<ContentBlock>,
        /// Present when the message is a steer that just applied: it crossed
        /// into the conversation, for the turn's next model request or as
        /// [`Self::SteeringDelivered`] says, under the id
        /// [`super::SESSION_STEER`] answered with. For one the session's queue
        /// kept ([`super::SessionPromptQuery::steer`]) that is the turn the
        /// queue lists it by. Replayed history carries none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        steer: Option<SteerId>,
    },
    /// More of the agent's reply.
    AgentMessageChunk { message: MessageId, text: String },
    /// More of the agent's reasoning.
    ThoughtChunk { message: MessageId, text: String },
    /// Opens or updates a tool call; absent fields are unchanged. Boxed:
    /// it is the largest event by far.
    ToolCall(Box<ToolCallUpdate>),
    /// The agent's plan, replacing any earlier one.
    Plan { entries: Vec<PlanEntry> },
    /// How full the model's context is, and what the session has cost.
    Usage {
        used_tokens: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        window_tokens: Option<u64>,
        /// The session's whole spend so far in millionths of a US dollar,
        /// so it stays exact, turns before a daemon restart included.
        /// Absent while no request has a price, as when every request ran
        /// on a local model (#1670).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cost_usd_micros: Option<u64>,
    },
    /// The session has a new title, as when the daemon named it after its
    /// first turn (#1670) or a client renamed it
    /// ([`super::SESSION_RENAME`]).
    TitleChanged { title: String },
    /// A context compaction began or ended. Each live one starts
    /// [`CompactionStatus::Started`] and ends with exactly one other
    /// status, under the same `id` (#1670). A replay sends a saved
    /// compaction as its [`CompactionStatus::Completed`] alone, after its
    /// [`Self::Handoff`] for a handoff.
    Compaction {
        id: CompactionId,
        status: CompactionStatus,
    },
    /// What compaction `compaction`, a [`CompactionTrigger::Handoff`],
    /// moves the session between. It always comes before the compaction's
    /// status that ends it: live right after its
    /// [`CompactionStatus::Started`], so a client can say where the
    /// session goes while the summary is written, and in a replay right
    /// before a saved handoff's [`CompactionStatus::Completed`], with no
    /// other event of that compaction before it. A completed live handoff
    /// sends it again right before its `Completed`, then carrying the
    /// [summary](super::ContextHandoff::summary), as a replay does. Key it
    /// by the compaction's id and keep the latest. The session runs
    /// on `handoff.to` only once the compaction completes: one that is
    /// cancelled or fails leaves it on `handoff.from`, its mode and its
    /// history as they were. A daemon that predates it sends none.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): carry a handoff as an optional handoff field of CompactionStatus::Started and CompactionStatus::Completed and remove SessionEvent::Handoff.
    ///
    /// Those struct variants are not `#[non_exhaustive]`, so a field is a
    /// major change; until then the handoff rides beside its compaction as
    /// this event, joined by the compaction's id.
    Handoff {
        compaction: CompactionId,
        // Boxed so the largest event stays small on every queue.
        handoff: Box<super::ContextHandoff>,
    },
    /// The turn sent the provider a model request and waits for its
    /// response. Says what the turn is doing until its next event.
    ProviderRequest,
    /// The provider discarded the response it was streaming, and the run
    /// asks for it again. What was sent of it cannot be taken back; the
    /// retried response starts new messages (#1670). A
    /// [`Self::ProviderRetry`] saying why follows.
    ResponseDiscarded,
    /// The turn asks the provider again, and why. Says what the turn is
    /// doing until its next event; a stream reset that discarded streamed
    /// output sends [`Self::ResponseDiscarded`] first.
    ProviderRetry {
        reason: RetryReason,
        /// How long the turn waits, from this event, before it asks again.
        /// Absent when no wait is scheduled.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        retry_after_ms: Option<u64>,
    },
    /// A titled card the session shows outside the conversation, such as a
    /// background result.
    Card {
        title: String,
        /// The body, for clients that render markdown.
        markdown: String,
        /// The same body as plain text, for clients that show text as is.
        plain: String,
        tone: CardTone,
        /// The card as Rho's TUI draws it, when it is a notification: its
        /// sender and recipient, preview, and what expanding it shows.
        /// Clients that draw their own cards ignore it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        display: Option<Box<crate::display::NotificationCard>>,
    },
    /// Something to tell the user that is not part of the conversation.
    Notice { text: String },
    /// The turn waits for an answer to `request`: a person's, with
    /// [`super::SESSION_ANSWER`] (#1660), or for a question anyone but the
    /// user may answer, the starting session's, with
    /// [`super::SESSION_ANSWER_QUESTION`].
    InputRequested { request: Box<InputRequest> },
    /// Input request `id` closed: a client answered it, the session that
    /// started this one answered its question, the turn withdrew it, or it
    /// timed out. Clients that show it stop.
    InputResolved {
        id: InputRequestId,
        resolution: Resolution,
    },
    /// Input request `id`'s timeout stopped: a client held it with
    /// [`super::SESSION_HOLD`], so it waits for an answer.
    InputHeld { id: InputRequestId },
    /// Question `id` moved to `held_by`, the session that may answer it
    /// now, or, absent, to the person ([`super::InputRequest::held_by`],
    /// which [`super::InputRequest::told_starter`] follows). Sent by a
    /// daemon with [`super::DaemonFeature::HeldQuestions`].
    InputHolderChanged {
        id: InputRequestId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        held_by: Option<super::SessionId>,
    },
    /// Input request `id`'s [`super::InputTimeout::queued`] clock started,
    /// as the older requests before it closed: the daemon answers it at
    /// `deadline_ms`, Unix time in milliseconds, unless a client answers or
    /// holds it first. At most once per request, and never once held.
    InputTimeoutStarted {
        id: InputRequestId,
        deadline_ms: u64,
    },
    /// Turn `turn` ended, and how (#1669).
    TurnEnded {
        turn: TurnId,
        outcome: super::TurnOutcome,
    },
    /// The session's options changed, as after [`super::SESSION_CONFIGURE`]
    /// or a plan approval's mode switch: all of them, replacing the last.
    OptionsChanged {
        // Boxed so the largest event stays small on every queue.
        options: Box<super::SessionOptions>,
    },
    /// The provider already took steer `id` mid-request: it can no longer
    /// be withdrawn ([`super::SESSION_UNSTEER`]), and still applies, as a
    /// [`Self::UserMessage`] carrying `id`, at the turn's next model request,
    /// or before the turn's end when it fails or is cancelled first.
    SteeringDelivered { id: SteerId },
    /// The daemon's keep-warm of the session's provider prompt cache
    /// changed: it started or stopped warming, sent a ping, or a ping
    /// cost something. Sent only for a session the daemon can keep warm, also
    /// after a switch to a model it cannot. Why warming stopped early is a
    /// [`Self::Notice`].
    CacheWarm {
        /// The pings sent, while the daemon warms the cache: a process
        /// holds it and no turn runs. Absent otherwise.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        warming: Option<CacheWarmProgress>,
        /// What the session's pings have cost since the daemon loaded it
        /// or its conversation last moved, in millionths of a US dollar.
        /// [`Self::Usage`]'s cost counts the pings too: a client that shows
        /// them apart takes this out of the latest usage cost. Absent while
        /// no ping had a price.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cost_usd_micros: Option<u64>,
    },
    /// The session's background work changed: its processes, workflow
    /// runs, and subagents still running, and those that ended whose result
    /// its model has not been given. The whole set, replacing the last one
    /// this stream or the attach response
    /// ([`super::SessionAttachResponse::background`]) gave. Sent as work
    /// starts and ends, and before a turn begins or ends, so a client hears
    /// how the work a turn takes up ended, and what a turn left running,
    /// before it hears of the turn.
    Background { work: Vec<super::BackgroundWork> },
    /// Whether the session is settled: no turn is under way, and neither
    /// the daemon nor the session's host will start one for work the
    /// session waits on, such as a subagent whose result the daemon delivers
    /// in a turn of its own. A level, which may go from settled to active
    /// again. `active` comes before the [`Self::State`] that starts a turn,
    /// and `settled` only after the one that ends it. An attach or observe of
    /// a loaded session ends its replay with the current activity, counted in
    /// [`super::SessionAttachResponse::replay_events`]. Streams that never
    /// report it, such as a subagent run's, send none: follow the turn's
    /// state there.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): report a session's activity as SessionAttachResponse::activity and stop replaying a trailing synthetic SessionEvent::Activity.
    ///
    /// `SessionAttachResponse` is not `#[non_exhaustive]`, so a field is a
    /// major change; until then the replay's last event carries the level.
    Activity { state: SessionActivity },
    /// The agent the session runs as, by its id, as
    /// [`super::SessionNewParams::agent`] takes it and the session saved
    /// it: `default` for the default agent, which is an id like any other,
    /// `worker`, or a workspace's own agent. A subagent's or workflow agent
    /// node's session names the agent it runs as. Every reset replay starts
    /// with it, since no saved transcript holds it, and a session an
    /// `/agent:` first prompt rebinds sends it again, before its new
    /// options.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): report the agent a session runs as in SessionOptions::agent and remove SessionEvent::Agent.
    ///
    /// `SessionOptions` is not `#[non_exhaustive]`, so a field is a major
    /// change; until then a reset replay carries the agent as this event.
    Agent { id: String },
    /// What a person chose, with
    /// [`super::SessionChange::StartedSessionPermissionMode`],
    /// [`super::SessionChange::StartedSessionModel`],
    /// [`super::SessionChange::StartedSessionRuntime`] and
    /// [`super::SessionChange::StartedSessionReasoning`], for the sessions
    /// this session starts through session control (the `sessions` tool's
    /// `new`): the permission mode, runtime, model and reasoning level they
    /// open with, as a flat object beside `type`. An absent part was not
    /// chosen, and such a session takes the config's mode, rho's own loop,
    /// the runtime's default model, and the config's level. Every reset
    /// replay sends it right after [`Self::Agent`], and every change to the
    /// choice sends it again.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): report the started sessions' permission mode, runtime, model and reasoning level in SessionOptions::started_session_defaults and remove SessionEvent::StartedSessionDefaults.
    ///
    /// `SessionOptions` is not `#[non_exhaustive]`, so a field is a major
    /// change; until then a reset replay carries the choice as this event.
    StartedSessionDefaults(super::StartedSessionDefaults),
    /// Sent after [`Self::Engine`] on reset when there is a source, and
    /// with [`Self::StartedSessionDefaults`] whenever either changes.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): fold StartedSessionsSource into StartedSessionDefaults.
    ///
    /// A new field would break Rust struct literals. Read both events until then.
    StartedSessionsSource(super::StartedSessionsSource),
    /// Persistent reasoning for new user turns. Sent on reset when supported,
    /// and whenever availability or the setting changes. No event on reset,
    /// or `enabled` absent, means unavailable. Never inherited or restored.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): move persistent reasoning into SessionOptions and remove SessionEvent::PersistentReasoning.
    ///
    /// Adding a field would break Rust struct literals. Until then read this
    /// event, not the options in the configure response.
    PersistentReasoning {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        enabled: Option<bool>,
    },
    /// What runs the session's turns, `engine`, and whether it can do each
    /// [`super::SessionCapability`] the daemon knows, every one listed, each
    /// it cannot with why. A client greys out what the session cannot do,
    /// with that reason, rather than infer it from the engine; a request for
    /// one is [`crate::ErrorCode::EngineUnsupported`]. Every reset replay of
    /// a loaded session sends it right after [`Self::StartedSessionDefaults`];
    /// its engine never changes while the session is loaded, but what it can
    /// do may, which the daemon sends live as a fresh one. A daemon that predates it sends none,
    /// and runs every session on rho's own loop, which can do everything.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): report the engine and capabilities in SessionOptions::engine and SessionOptions::capabilities and remove SessionEvent::Engine.
    ///
    /// `SessionOptions` is not `#[non_exhaustive]`, so a field is a major
    /// change; until then a reset replay carries them as this event.
    Engine {
        engine: super::AgentRuntime,
        capabilities: Vec<super::SessionCapabilityStatus>,
    },
    /// The options the session's runtime's agent opens it with
    /// ([`super::SessionNewParams::runtime_options`]), by option id: every
    /// one, an option left out keeping the agent's default. Every reset
    /// replay of a session of another runtime than rho's sends it right
    /// after [`Self::Engine`], and a
    /// [`super::SessionChange::RuntimeOptions`] sends it again. A session on
    /// rho's own loop, or of a daemon that does not name
    /// [`super::DaemonFeature::RuntimeOptions`], sends none.
    RuntimeOptions {
        options: std::collections::BTreeMap<String, String>,
    },
    /// The session's pull requests changed: one was linked, unlinked,
    /// watched, or read with a change. All of them, replacing what
    /// [`super::SESSION_PULL_REQUEST_LIST`] or the last of these gave. Sent
    /// only once they differ from what this stream last sent, so a quiet
    /// read sends nothing; a client showing a pull request whose summary
    /// moved reissues [`super::SESSION_PULL_REQUEST_SHOW`] for its detail.
    PullRequests {
        // Boxed so the largest event stays small on every queue.
        pull_requests: Box<super::SessionPullRequests>,
    },
    /// The session's mark changed, as when a client set or cleared it
    /// ([`super::SESSION_MARK`]) or the daemon marked the session done for
    /// a merged pull request; absent once cleared. Saved conversations hold
    /// none: [`super::SESSION_LIST`] reports the mark a session has.
    MarkChanged {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mark: Option<super::SessionMark>,
    },
    /// The session's browser changed: it started, unloaded or crashed, a
    /// tab opened, closed, loaded or became current, or the driver changed
    /// ([`super::BROWSER_CONTROL`]). The whole browser, replacing the last
    /// one this stream gave. A session whose browser tools never ran sends
    /// none, and a daemon without a browser never sends it. An attach or
    /// observe of a session that has used its browser replays the current
    /// one just before the trailing [`Self::Activity`], counted in
    /// [`super::SessionAttachResponse::replay_events`].
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): report a session's browser as SessionAttachResponse::browser and stop replaying a trailing synthetic SessionEvent::Browser.
    ///
    /// `SessionAttachResponse` is not `#[non_exhaustive]`, so a field is a
    /// major change; until then the replay carries the browser as this
    /// event.
    Browser {
        // Boxed so the largest event stays small on every queue.
        browser: Box<super::SessionBrowser>,
    },
    /// What the person is likely to type next, `text`, a guess to show in an
    /// empty message box and never to send or act on by itself: one line of
    /// plain text, checked by the daemon. Absent `text` withdraws the last
    /// one, as when a turn starts. Replaces the last one this stream gave,
    /// and only a daemon with the `behavior.suggest_next_message` setting on
    /// sends any. No saved conversation holds it. An attach or observe of a
    /// loaded session that has one replays it just before the trailing
    /// [`Self::Activity`], counted in
    /// [`super::SessionAttachResponse::replay_events`].
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): report a session's suggestion as SessionAttachResponse::suggestion and stop replaying a trailing synthetic SessionEvent::Suggestion.
    ///
    /// `SessionAttachResponse` is not `#[non_exhaustive]`, so a field is a
    /// major change; until then the replay carries the suggestion as this
    /// event.
    Suggestion {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
    },
    /// How a turn of the saved conversation ended, after its last saved row
    /// and in that row's entry. Only a replay and a
    /// [`super::SESSION_HISTORY`] page hold it. Take a saved turn's end from
    /// it alone: once a replay held one, ignore each [`Self::TurnEnded`] of
    /// that replay whose turn no [`Self::State`] of the replay started,
    /// which repeats the last turn's end with its id and whole outcome, for
    /// a client that reports that turn alone, as `rho attach` does. A turn cut
    /// off before it saved its end, as one the daemon died in, is
    /// [`super::PastEnd::Stopped`]. One an older rho left without an end has
    /// none, and of the turns another runtime ran, only the last has one.
    PastTurnEnd {
        end: super::PastEnd,
        /// How long the turn ran. Absent for one cut off before it saved
        /// its end, one an older rho saved, and one another runtime ran.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        duration_ms: Option<u64>,
        /// Why it failed, for one that ended as [`super::PastEnd::Failed`].
        /// Absent for one an older rho saved.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<super::TurnError>,
    },
    /// The session's queue changed: all of it, replacing the last one this
    /// stream or the attach answer ([`super::SessionAttachResponse::queue`])
    /// gave.
    // Boxed so the largest event stays small on every queue.
    Queue(Box<super::SessionQueue>),
    /// The tokens the session has used so far, over the same requests as
    /// [`Self::Usage`]'s cost: every purpose (turns, compaction, titles,
    /// prompt suggestions, keep-warm pings, advisor, permission classifier)
    /// and the sessions it started directly, such as subagents, turns before
    /// a daemon restart included. Sent after each [`Self::Usage`], live and
    /// in a replay, once a request reported tokens. Daemons before 3.35
    /// never send it.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): fold SessionEvent::TokenUsage into a tokens field of SessionEvent::Usage and JobUsage.
    ///
    /// Neither is `#[non_exhaustive]`, so a field is a major change; until
    /// then read both events.
    TokenUsage(super::TokenUsage),
    /// A value a newer daemon sends that this crate does not know; daemons
    /// never send it.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

impl SessionEvent {
    /// A [`Self::ToolCall`] carrying `update`.
    pub fn tool_call(update: ToolCallUpdate) -> Self {
        Self::ToolCall(Box::new(update))
    }
}

/// Opens a tool call, or updates the one with the same `id`. Absent fields
/// are unchanged.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ToolCallUpdate {
    pub id: ToolCallId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<ToolKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<ToolStatus>,
    /// The tool's input, as the model wrote it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_input: Option<serde_json::Value>,
    /// Replaces the call's content when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<Vec<ToolContent>>,
    /// Files the call touches.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locations: Option<Vec<Location>>,
    /// The call's card as Rho's TUI draws it; replaces the call's display
    /// when present. While the call runs it is a
    /// [`Presentation::Card`](crate::display::Presentation::Card) that each
    /// start and progress update replaces; a finished call's is its final
    /// presentation, which may be a summary card or a notification. A call
    /// that closes `failed` without one was cut off: clients show its last
    /// card as interrupted. Images the call produced stay in `content`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display: Option<crate::display::Presentation>,
}

/// What a tool does, so a client can pick an icon or a layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ToolKind {
    Read,
    Edit,
    Delete,
    Move,
    Search,
    Execute,
    Think,
    Fetch,
    SwitchMode,
    Other,
    /// A value a newer daemon sends that this crate does not know; daemons
    /// never send it.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// Where a tool call is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ToolStatus {
    Pending,
    InProgress,
    Completed,
    Failed,
    /// A cancel of the turn interrupted it. A client that predates this
    /// status reads it as [`Self::Unknown`].
    Cancelled,
    /// A value a newer daemon sends that this crate does not know; daemons
    /// never send it.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// One piece of what a tool call shows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum ToolContent {
    Text {
        text: String,
    },
    Image {
        mime_type: String,
        /// Base64.
        data: String,
    },
    /// A file change; `old_text` is absent for a new file. A deleted file
    /// has `deleted` set and an empty `new_text`, which an emptied file
    /// also has.
    Diff {
        path: PathBuf,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        old_text: Option<String>,
        new_text: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        deleted: bool,
    },
    /// A move: the file at `from` now lives at `path`. The same call also
    /// reports `from` deleted and `path` as a new file, each a
    /// [`Self::Diff`], so a client that does not know this variant sees a
    /// deletion and a new file.
    ///
    /// NEXT_MAJOR(rho-protocol): fold into [`Self::Diff`] as a `moved_from`
    /// field on the new file's diff, and stop reporting the source deleted;
    /// `Diff` is not `#[non_exhaustive]`, so a new field is a major change.
    Moved {
        from: PathBuf,
        path: PathBuf,
    },
    /// An A2UI surface the `ui` tool shows the user: `messages` are checked
    /// A2UI v1.0 agent-to-renderer messages, all about surface `surface`,
    /// for the client's A2UI processor. A call has at most one, and every
    /// update of the call repeats it unchanged, so a client applies the
    /// messages once per call: when it first sees them, live or in a
    /// replay. The user's actions on the surface go back with
    /// [`super::SESSION_SURFACE_ACTION`]. Only a session opened with
    /// [`super::Surfaces::Drawn`] sends it.
    Surface {
        surface: String,
        messages: Vec<serde_json::Value>,
    },
    /// The background process the call started, by its
    /// [`super::SessionProcess::id`], which shows its output: a client
    /// reads that with [`super::SESSION_PROCESSES`] while the session lists
    /// the process as [`super::BackgroundItem::Process`].
    Terminal {
        process: String,
    },
    /// The browser tab a finished call acted on, opened, or switched to, by
    /// its id, such as `tab-2`: a client shows it with
    /// [`super::BROWSER_WATCH`] while [`super::SessionEvent::Browser`]
    /// lists it. A call that failed, one about the tab list or one that
    /// closed a tab, and a replay of a saved call, have none.
    Browser {
        tab: String,
    },
    /// The element a finished click or hover by ref acted on, and where it
    /// was in the tab's viewport just before: a client outlines it over the
    /// tab's frames. It follows the call's [`Self::Browser`]. A call by
    /// coordinate, one that failed, any other browser call, and a replay of
    /// a saved call, have none.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): fold BrowserElement into ToolContent::Browser as an optional `element` field.
    ///
    /// `Browser` is a struct variant, so a new field on it is a major
    /// change; until then the element comes as its own item.
    BrowserElement(super::BrowserElement),
    /// The subagent a finished `agent` call started, whether it still runs
    /// or not. The reference is saved with the call, so a replay sends it
    /// after a daemon restart too. A call that failed has none, and neither
    /// does a replay of a call a daemon before 3.10 saved.
    Subagent(super::SubagentRef),
    /// The session a `sessions` call named or started, such as the one a
    /// `prompt`, `wait`, or `answer` acted on, or the one a `new` opened,
    /// for a client to link to. A call that failed, or that named no single
    /// session (a `list`, or a history `search`, `recall`, or anchored
    /// `read`), has none.
    Session(SessionRef),
    /// An item the daemon left out, in its place, for a client to fetch
    /// by its ref with [`super::SESSION_TOOL_OUTPUT`]. Only a subscription
    /// or history page that asked with [`super::ToolOutputDeferral`] gets
    /// one, so a client that does not know this variant never sees it.
    Deferred(super::DeferredItem),
    /// A value a newer daemon sends that this crate does not know; daemons
    /// never send it.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// A session another session's call names, as [`ToolContent::Session`]
/// carries it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionRef {
    pub session: super::SessionId,
    /// What the call did to the session: started it, or named one there
    /// before it. Absent from a daemon before 3.10.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call: Option<SessionCall>,
}

impl SessionRef {
    /// The session `session`, named by a call that does not say how.
    pub fn new(session: super::SessionId) -> Self {
        Self {
            session,
            call: None,
        }
    }

    /// The session, named by a call that did to it as `call` says.
    pub fn called(self, call: SessionCall) -> Self {
        Self {
            call: Some(call),
            ..self
        }
    }
}

/// What a `sessions` call did to the session it names, as
/// [`SessionRef::call`] says. Protocol minors may add kinds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum SessionCall {
    /// The call started the session: a `new`.
    Started,
    /// The call named a session there before it, which it acted on or
    /// followed: a `prompt`, `steer`, `wait`, `read`, `answer` or `cancel`.
    Named,
    /// A kind a newer daemon sends.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// One piece of a prompt or a user message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum ContentBlock {
    Text {
        text: String,
    },
    Image {
        mime_type: String,
        /// Base64.
        data: String,
    },
    /// An image a [`super::HistoryFilter::Messages`] page left out.
    DeferredImage {
        mime_type: String,
    },
    /// A text resource embedded whole, such as a file the user attached.
    Resource {
        uri: String,
        text: String,
    },
    /// A resource the user points at without its contents.
    ResourceLink {
        uri: String,
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<String>,
    },
    /// Text the client adds to a prompt that the person did not write, such
    /// as a host's instructions. Only a prompt carries it: the model gets it
    /// as written, ahead of the prompt's other blocks, and the daemon never
    /// saves or shows it as part of the user message.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): move prompt context to a
    /// `SessionPromptParams::context: Vec<String>` field and remove
    /// `ContentBlock::Context`.
    ///
    /// A new field on `SessionPromptParams`, which is not
    /// `#[non_exhaustive]`, is a major change, so context rides in the
    /// content as this variant until then. A user message never holds it.
    Context {
        text: String,
    },
    /// A block a newer peer sends that this crate does not know; nothing
    /// sends it.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// Where a compaction is. Every status but `started` ends it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum CompactionStatus {
    Started {
        /// What started it. Absent from a daemon that does not say.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        trigger: Option<CompactionTrigger>,
    },
    Completed {
        /// The context before and after.
        counts: CompactionCounts,
    },
    /// The turn was cancelled before the compaction finished.
    Cancelled,
    /// It failed, or the run ended before it reported a result.
    Failed { error: String },
    /// A value a newer daemon sends that this crate does not know; daemons
    /// never send it.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// What started a compaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum CompactionTrigger {
    /// A `/compact` prompt: the turn runs the compaction and no model
    /// request, and its reply says again what the compaction did.
    Command,
    /// The session itself. Within a model turn: the context reached its
    /// threshold, or a request overflowed the model's window. Or between
    /// turns, with none under way: the session was quiet, and its provider's
    /// prompt cache was about to run out. A prompt sent meanwhile waits.
    Automatic,
    /// A handoff: a change of the session's model or runtime that hands
    /// the conversation over, or a `/handoff` prompt asking to start over
    /// on the same model. The compaction keeps
    /// nothing provider-native, and once it completes the session runs on
    /// what the [`SessionEvent::Handoff`] under the compaction's id names.
    Handoff,
    /// A value a newer daemon sends that this crate does not know; daemons
    /// never send it.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// A completed compaction's context before and after it, as rho counts
/// them: messages, and locally estimated tokens. A compaction that removed
/// nothing reports the same counts on both sides.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CompactionCounts {
    pub previous_messages: u64,
    pub current_messages: u64,
    pub previous_tokens: u64,
    pub current_tokens: u64,
    /// What the compaction itself cost, when the session prices it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd_micros: Option<u64>,
}

/// Why a turn asks the provider again ([`SessionEvent::ProviderRetry`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum RetryReason {
    /// The provider limited the rate of requests.
    RateLimit,
    /// Another failure that may pass, such as a server error.
    ProviderError,
    /// The provider's response was malformed.
    InvalidResponse,
    /// The request overflowed the model's context; the turn compacts it
    /// first.
    ContextOverflow,
    /// One request failed and the provider sends it again; no response was
    /// discarded.
    RequestFailed,
    /// A value a newer daemon sends that this crate does not know; daemons
    /// never send it.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// How a [`SessionEvent::Card`] reads, so a client can color it or show a
/// card that reports an error as failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum CardTone {
    Neutral,
    Accent,
    Success,
    Warning,
    Error,
    /// A value a newer daemon sends that this crate does not know; daemons
    /// never send it.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// A file a tool call touches, and the line when one applies.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Location {
    pub path: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
}

/// One step of the agent's plan.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PlanEntry {
    pub content: String,
    pub status: PlanStatus,
}

/// Where a plan step is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum PlanStatus {
    Pending,
    InProgress,
    Completed,
    /// A value a newer daemon sends that this crate does not know; daemons
    /// never send it.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

#[cfg(test)]
#[path = "event_tests.rs"]
mod tests;
