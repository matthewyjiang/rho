//! A session's saved entries as resume points that outlast its stream, a
//! replay bounded to the newest of them, and paging back through the rest.
//!
//! An entry is one saved display row of the session's conversation: a
//! message, a tool result, or a card, as the session's file keeps it. A
//! [`SESSION_EVENT`](super::SESSION_EVENT) whose
//! [`SessionEventEnvelope::after_entry`](super::SessionEventEnvelope::after_entry)
//! is set marks where the saved conversation stands in the stream: the
//! events before it show the session's saved conversation up to and
//! including that entry, and nothing saved after it. A client keeps the last
//! one the stream sent. Its seq cursor ([`super::Cursor`]) dies with the
//! stream, when the daemon unloads the session or restarts; this one does
//! not, so an attach that sends it ([`SessionAttachQuery::after_entry`])
//! resumes with the entries saved since instead of the whole conversation.
//! A daemon does this once it names [`super::DaemonFeature::EntryCursors`].
//!
//! An attach that resets may ask for a [`ReplayWindow`]: the newest entries
//! that fit in a byte budget, then the events since the last save. The
//! answer names the newest entry left out ([`SessionAttachAnswer::earlier`]),
//! and [`SESSION_HISTORY`] sends the older ones a page at a time. A daemon
//! does this once it names [`super::DaemonFeature::ReplayWindows`].
//!
//! A daemon without them stamps no event, ignores both query fields,
//! replays whole, and answers [`SESSION_HISTORY`] with
//! [`crate::ErrorCode::MethodNotFound`]. Whatever starts after an entry, a
//! resumed tail, a windowed reset's saved conversation, or a history page,
//! stamps its first event with that entry.

use std::{collections::BTreeSet, fmt};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{
    SessionAttachParams, SessionAttachResponse, SessionEvent, SessionId, SessionObserveParams,
};
use crate::display::NotificationInfo;

/// Send a page of a session's saved conversation, older than a replay or an
/// earlier page sent: the newest entries through an entry that fit in a
/// byte budget. A session the daemon has loaded is read as its stream holds
/// it; a saved one it has not is read from its file, as
/// [`super::SESSION_OBSERVE`] reads it, without loading it. An entry the
/// session's conversation does not hold, as after a rewind moved it, is
/// [`crate::ErrorCode::ConversationMoved`]: attach again. A daemon that does
/// not name [`super::DaemonFeature::ReplayWindows`] answers
/// [`crate::ErrorCode::MethodNotFound`].
pub const SESSION_HISTORY: &str = "rho/session/history";

/// One saved entry of a session's conversation, as
/// [`SessionEventEnvelope::after_entry`](super::SessionEventEnvelope::after_entry)
/// names it. Opaque, and the same on every load of the session, so a client
/// keeps it across unloads and daemon restarts. Entries have an order, the
/// conversation's, but their ids do not show it: compare none.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(transparent)]
pub struct EntryId(String);

impl EntryId {
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for EntryId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// How much of a session's saved conversation a reset replays: the newest
/// entries whose events fit in `max_bytes`, counting each event's `event`
/// and `notification` as JSON as it is sent, with its tool output deferred
/// when the query asked ([`super::ToolOutputDeferral`]), and at least the
/// newest one, however large. It does not count what a surface shown whole
/// adds ([`super::ToolContent::Surface`]).
/// The events since the last save, the turn in progress among them, follow
/// whole, outside the budget. The window's first saved-conversation event
/// carries [`SessionAttachAnswer::earlier`] as its `after_entry`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ReplayWindow {
    pub max_bytes: u64,
}

impl ReplayWindow {
    /// The newest entries that fit in `max_bytes`.
    pub fn new(max_bytes: u64) -> Self {
        Self { max_bytes }
    }
}

/// What [`super::SESSION_ATTACH`] reads: [`SessionAttachParams`], flat, and
/// what that struct cannot take in a protocol minor. A daemon that reads
/// only [`SessionAttachParams`] ignores the rest.
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): add after_entry, window, known_surfaces and defer_tool_output to SessionAttachParams and SessionObserveParams, unattended to SessionAttachParams, and resumed_after, earlier and missing to SessionAttachResponse, and remove SessionAttachQuery, SessionObserveQuery, SessionAttachAnswer, SessionAttachQueried, SessionObserveQueried, Service::attach_session_query and Service::observe_session_query.
///
/// `SessionAttachParams` has only public fields and is not
/// `#[non_exhaustive]`, so a field is a major change. Until then the schema
/// publishes [`super::SESSION_ATTACH`] with this type, and a client sends
/// it with [`super::SessionAttachQueried`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionAttachQuery {
    #[serde(flatten)]
    pub params: SessionAttachParams,
    /// The last [`SessionEventEnvelope::after_entry`](super::SessionEventEnvelope::after_entry)
    /// the stream sent this client (not one a [`SESSION_HISTORY`] page
    /// carried), to resume after it when `params.after` cannot: the stream
    /// changed, as after an unload or a daemon restart, or no longer buffers
    /// that cursor. The daemon then answers with a
    /// [`ReplayStart::AfterEntry`] ([`SessionAttachAnswer::start`]). An entry
    /// the session's conversation no longer holds, as after a rewind,
    /// resets. A daemon that does not name
    /// [`super::DaemonFeature::EntryCursors`] ignores it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_entry: Option<EntryId>,
    /// Bounds a reset to the newest entries ([`ReplayWindow`]). A resume
    /// from `after_entry` that would send more than such a reset resets this
    /// way instead; one that would not resumes, even when the newest entry
    /// alone is past the window. Absent, a reset replays the whole
    /// conversation. A daemon that does not name
    /// [`super::DaemonFeature::ReplayWindows`] ignores it, as does a session
    /// an agent runtime ran, which saves no entries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<ReplayWindow>,
    /// IDs of the surfaces this client still has for this session, not every
    /// surface it has seen. On a resume the first update to a missing surface
    /// carries it whole. An empty list means none; omit to receive updates
    /// unchanged. Resets and older daemons ignore this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub known_surfaces: Option<BTreeSet<String>>,
    /// Leaves large tool output out of the replay and the live events that
    /// follow, for [`super::SESSION_TOOL_OUTPUT`] to fetch
    /// ([`super::ToolOutputDeferral`]); absent, every item comes whole. It
    /// holds until the client attaches or observes the session again. A
    /// daemon that does not name [`super::DaemonFeature::DeferredToolOutput`]
    /// ignores it, as does a session an agent runtime ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub defer_tool_output: Option<super::ToolOutputDeferral>,
    /// As [`super::SessionNewParams::unattended`], for a session this attach
    /// reopens. One that is loaded is attached to as it is.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unattended: bool,
}

impl From<SessionAttachParams> for SessionAttachQuery {
    fn from(params: SessionAttachParams) -> Self {
        Self::new(params)
    }
}

impl SessionAttachQuery {
    /// `params`, resuming from its cursor alone and replaying whole.
    pub fn new(params: SessionAttachParams) -> Self {
        Self {
            params,
            after_entry: None,
            window: None,
            known_surfaces: None,
            defer_tool_output: None,
            unattended: false,
        }
    }

    /// From a client that shows no warning ([`Self::unattended`]).
    pub fn unattended(mut self) -> Self {
        self.unattended = true;
        self
    }

    /// Resumes after `entry` when the seq cursor cannot.
    pub fn with_after_entry(mut self, entry: EntryId) -> Self {
        self.after_entry = Some(entry);
        self
    }

    /// Reports just the surface IDs the client retains on a resume.
    pub fn with_known_surfaces(mut self, ids: impl IntoIterator<Item = String>) -> Self {
        self.known_surfaces = Some(ids.into_iter().collect());
        self
    }

    /// Bounds a reset to `window`.
    pub fn with_window(mut self, window: ReplayWindow) -> Self {
        self.window = Some(window);
        self
    }

    /// Leaves the tool output `deferral` names for
    /// [`super::SESSION_TOOL_OUTPUT`].
    pub fn with_defer_tool_output(mut self, deferral: super::ToolOutputDeferral) -> Self {
        self.defer_tool_output = Some(deferral);
        self
    }
}

/// What [`super::SESSION_OBSERVE`] reads: [`SessionObserveParams`], flat,
/// with [`SessionAttachQuery`]'s `after_entry`, `window`, `known_surfaces` and
/// `defer_tool_output` beside it. A
/// session observed unloaded has no stream, so it resumes from an entry
/// alone, and resets without one.
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): add after_entry, window, known_surfaces and defer_tool_output to SessionAttachParams and SessionObserveParams, unattended to SessionAttachParams, and resumed_after, earlier and missing to SessionAttachResponse, and remove SessionAttachQuery, SessionObserveQuery, SessionAttachAnswer, SessionAttachQueried, SessionObserveQueried, Service::attach_session_query and Service::observe_session_query.
///
/// `SessionObserveParams` has only public fields and is not
/// `#[non_exhaustive]`, so a field is a major change. Until then the schema
/// publishes [`super::SESSION_OBSERVE`] with this type, and a client sends
/// it with [`super::SessionObserveQueried`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionObserveQuery {
    #[serde(flatten)]
    pub params: SessionObserveParams,
    /// As [`SessionAttachQuery::after_entry`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_entry: Option<EntryId>,
    /// As [`SessionAttachQuery::window`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<ReplayWindow>,
    /// As [`SessionAttachQuery::known_surfaces`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub known_surfaces: Option<BTreeSet<String>>,
    /// As [`SessionAttachQuery::defer_tool_output`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub defer_tool_output: Option<super::ToolOutputDeferral>,
}

impl From<SessionObserveParams> for SessionObserveQuery {
    fn from(params: SessionObserveParams) -> Self {
        Self::new(params)
    }
}

impl SessionObserveQuery {
    /// `params`, resuming from its cursor alone and replaying whole.
    pub fn new(params: SessionObserveParams) -> Self {
        Self {
            params,
            after_entry: None,
            window: None,
            known_surfaces: None,
            defer_tool_output: None,
        }
    }

    /// Resumes after `entry` when the seq cursor cannot.
    pub fn with_after_entry(mut self, entry: EntryId) -> Self {
        self.after_entry = Some(entry);
        self
    }

    /// Reports just the surface IDs the client retains on a resume.
    pub fn with_known_surfaces(mut self, ids: impl IntoIterator<Item = String>) -> Self {
        self.known_surfaces = Some(ids.into_iter().collect());
        self
    }

    /// Bounds a reset to `window`.
    pub fn with_window(mut self, window: ReplayWindow) -> Self {
        self.window = Some(window);
        self
    }

    /// Leaves the tool output `deferral` names for
    /// [`super::SESSION_TOOL_OUTPUT`].
    pub fn with_defer_tool_output(mut self, deferral: super::ToolOutputDeferral) -> Self {
        self.defer_tool_output = Some(deferral);
        self
    }
}

/// What a [`super::SESSION_ATTACH`] or [`super::SESSION_OBSERVE`] answer
/// carries: [`SessionAttachResponse`], flat, and what that struct cannot take
/// in a protocol minor. A client that reads only [`SessionAttachResponse`]
/// ignores the rest.
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): add after_entry, window, known_surfaces and defer_tool_output to SessionAttachParams and SessionObserveParams, unattended to SessionAttachParams, and resumed_after, earlier and missing to SessionAttachResponse, and remove SessionAttachQuery, SessionObserveQuery, SessionAttachAnswer, SessionAttachQueried, SessionObserveQueried, Service::attach_session_query and Service::observe_session_query.
///
/// `SessionAttachResponse` has only public fields and is not
/// `#[non_exhaustive]`, so a field is a major change. Until then the schema
/// publishes both methods' result as this type.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionAttachAnswer {
    #[serde(flatten)]
    pub response: SessionAttachResponse,
    /// Set on a [`super::Replay::Tail`] that resumes from the query's
    /// `after_entry`, not from its seq cursor; absent on every other answer.
    /// Read both fields through [`Self::start`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resumed_after: Option<EntryId>,
    /// Set on a [`super::Replay::Reset`] a [`ReplayWindow`] bounded, when it
    /// left older saved entries out: those up to and including this one,
    /// which [`SESSION_HISTORY`] pages back through from `through: earlier`.
    /// Absent on every tail, and on a reset that starts at the session's
    /// beginning.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub earlier: Option<EntryId>,
    /// The session's queue; absent when nothing waits, as from a daemon
    /// that does not name [`super::DaemonFeature::PromptQueue`].
    ///
    /// NEXT_MAJOR(rho-protocol): move SessionAttachAnswer::queue into SessionAttachResponse.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue: Option<super::SessionQueue>,
    /// What the session runs without because a hooks file is wrong, as its
    /// hooks report lists it ([`super::SessionHooksReport::missing`]), which
    /// a daemon refuses during a turn. A client that shows it tells the
    /// person at once. Empty from a daemon of an earlier minor, on an
    /// observe of a session that is neither loaded nor written by a run
    /// under way of a subagent or a workflow's agent, and for a run on an
    /// external agent runtime, which runs none of Rho's hooks.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing: Vec<super::MissingHook>,
}

impl SessionAttachAnswer {
    /// `response`, replayed from its cursor or whole.
    pub fn new(response: SessionAttachResponse) -> Self {
        Self {
            response,
            resumed_after: None,
            earlier: None,
            queue: None,
            missing: Vec::new(),
        }
    }

    /// What waits in the session's queue (see [`Self::queue`]).
    #[must_use]
    pub fn with_queue(mut self, queue: super::SessionQueue) -> Self {
        self.queue = Some(queue);
        self
    }

    /// The session runs without `missing` (see [`Self::missing`]).
    pub fn with_missing(mut self, missing: Vec<super::MissingHook>) -> Self {
        self.missing = missing;
        self
    }

    /// The replay resumes after `entry` (see [`Self::resumed_after`]).
    pub fn with_resumed_after(mut self, entry: EntryId) -> Self {
        self.resumed_after = Some(entry);
        self
    }

    /// The replay leaves out the entries through `entry` (see
    /// [`Self::earlier`]).
    pub fn with_earlier(mut self, entry: EntryId) -> Self {
        self.earlier = Some(entry);
        self
    }

    /// What the replay after the answer starts with: `replay`, read with
    /// [`Self::resumed_after`] and [`Self::earlier`]. A field the replay
    /// kind does not take is ignored.
    pub fn start(&self) -> ReplayStart<'_> {
        ReplayStart::of(
            self.response.replay,
            self.resumed_after.as_ref(),
            self.earlier.as_ref(),
        )
    }
}

/// What the replay after a [`SessionAttachAnswer`] starts with, and what a
/// client does with the events it holds. Closed, as [`super::Replay`] is.
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): replace Replay::Tail with SessionAttachAnswer::resumed_after by a Replay variant carrying the resumed entry, and remove ReplayStart and SessionAttachAnswer::start.
///
/// [`super::Replay`] is closed and has no variant for a resume from an
/// entry, so the answer tells it with a field until the major; match this
/// instead of `replay`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReplayStart<'a> {
    /// The events after the client's seq cursor follow: it keeps every
    /// event it holds.
    Tail,
    /// The events after saved entry `entry` follow, on the answer's
    /// stream: the client drops the first event it holds that carried
    /// `entry` as its `after_entry`, and every event after it, takes the
    /// answer's stream, and takes the replay in their place. The replay is
    /// what a reset would send from the event that carries `entry`,
    /// numbered as a reset numbers its events, after the state events a
    /// reset starts with, such as [`SessionEvent::Agent`], which may
    /// repeat what the client had. Its first event carries `entry`.
    AfterEntry(&'a EntryId),
    /// The client drops what it holds of the session, cursors included:
    /// the saved conversation follows, then the events since the last
    /// save. With `earlier`, the conversation starts after that entry, and
    /// its first event carries it.
    Reset { earlier: Option<&'a EntryId> },
}

impl<'a> ReplayStart<'a> {
    /// `replay`, read with an answer's `resumed_after` and `earlier`.
    fn of(
        replay: super::Replay,
        resumed_after: Option<&'a EntryId>,
        earlier: Option<&'a EntryId>,
    ) -> Self {
        match (replay, resumed_after) {
            (super::Replay::Tail, Some(entry)) => Self::AfterEntry(entry),
            (super::Replay::Tail, None) => Self::Tail,
            (super::Replay::Reset, _) => Self::Reset { earlier },
        }
    }
}

/// Params of [`SESSION_HISTORY`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionHistoryParams {
    pub session: SessionId,
    /// The newest entry to send: an answer's [`SessionAttachAnswer::earlier`]
    /// or [`SessionHistoryResponse::earlier`].
    pub through: EntryId,
    /// How many bytes of events to send, counted as [`ReplayWindow`]
    /// counts them: the newest whole entries through `through` that fit,
    /// and at least one. A page also stops before an entry that would take
    /// it past one message ([`crate::MAX_LINE_BYTES`]); an entry too large
    /// for a message alone is sent as a [`SessionEvent::Notice`] that says
    /// so, so paging goes on past it.
    pub max_bytes: u64,
    /// As [`SessionAttachQuery::defer_tool_output`], for the page's events.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub defer_tool_output: Option<super::ToolOutputDeferral>,
    /// Which of the page's events to send; all of them when absent.
    /// `max_bytes` still counts every event, so it bounds what the daemon
    /// reads, and a page may come back empty with an
    /// [`SessionHistoryResponse::earlier`] to go on from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub only: Option<HistoryFilter>,
}

/// Which events a [`SESSION_HISTORY`] page sends.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum HistoryFilter {
    /// What was said: [`SessionEvent::UserMessage`],
    /// [`SessionEvent::AgentMessageChunk`], and the calls of a bot's
    /// `message_channel` tool that sent their message. Each carries its
    /// [`HistoryEvent::entry`] in place of an `after_entry`, and has its
    /// images as [`super::ContentBlock::DeferredImage`].
    Messages,
}

impl SessionHistoryParams {
    /// A page of `max_bytes` through `through`, every item whole.
    pub fn new(session: SessionId, through: EntryId, max_bytes: u64) -> Self {
        Self {
            session,
            through,
            max_bytes,
            defer_tool_output: None,
            only: None,
        }
    }

    /// Asks only for the events `filter` names.
    pub fn with_only(mut self, filter: HistoryFilter) -> Self {
        self.only = Some(filter);
        self
    }

    /// Leaves the tool output `deferral` names for
    /// [`super::SESSION_TOOL_OUTPUT`].
    pub fn with_defer_tool_output(mut self, deferral: super::ToolOutputDeferral) -> Self {
        self.defer_tool_output = Some(deferral);
        self
    }
}

/// Result of [`SESSION_HISTORY`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionHistoryResponse {
    /// The page's events, oldest first, as a reset replays the saved
    /// conversation: the entries' own events, none of the state a reset
    /// adds around them, such as [`SessionEvent::Agent`] or
    /// [`SessionEvent::Usage`]. The first carries the entry before the page
    /// as its `after_entry`, when there is one; each stamp holds counting
    /// the pages before it. A client keeps none of them as its cursor.
    pub events: Vec<HistoryEvent>,
    /// The newest entry the page left out, to send as the next page's
    /// `through`; absent once the page reaches the session's beginning.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub earlier: Option<EntryId>,
}

impl SessionHistoryResponse {
    /// Builds it from each of its fields.
    pub fn new(events: Vec<HistoryEvent>, earlier: Option<EntryId>) -> Self {
        Self { events, earlier }
    }
}

/// One event of a [`SESSION_HISTORY`] page: what a
/// [`super::SessionEventEnvelope`] carries of a replayed event, without the
/// session, which the request named, or a seq, which saved entries have
/// none of.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct HistoryEvent {
    pub event: SessionEvent,
    /// As [`super::SessionEventEnvelope::at`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<u64>,
    /// As [`super::SessionEventEnvelope::notification`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notification: Option<Box<NotificationInfo>>,
    /// As [`super::SessionEventEnvelope::after_entry`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_entry: Option<EntryId>,
    /// The saved entry that shows the event, on a page of
    /// [`HistoryFilter::Messages`] alone: a page of one byte `through` it
    /// has the message whole.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry: Option<EntryId>,
    /// As [`super::SessionEventEnvelope::origin`].
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): add origin to SessionEvent::UserMessage and remove SessionEventEnvelope::origin, HistoryEvent::origin and StreamEvent::origin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<super::MessageOrigin>,
    /// What the person replied or reacted to in a bot’s private chat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub about: Option<Box<super::PromptAbout>>,
}

impl HistoryEvent {
    /// `event`, with no time, notification, entry or origin.
    pub fn new(event: SessionEvent) -> Self {
        Self {
            event,
            at: None,
            notification: None,
            after_entry: None,
            entry: None,
            origin: None,
            about: None,
        }
    }
}

#[cfg(test)]
#[path = "entries_tests.rs"]
mod tests;
