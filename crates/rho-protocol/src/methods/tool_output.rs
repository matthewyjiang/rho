//! Tool output a client fetches when it shows it, instead of with every
//! replay and live event.
//!
//! A client that attaches, observes, or pages history with
//! [`ToolOutputDeferral`] gets each large `text`, `image`, or `diff` item of
//! a finished tool call's [`ToolContent`] as a [`ToolContent::Deferred`] in
//! its place, which names the item by a [`ToolOutputRef`]. It reads the
//! items it shows with [`SESSION_TOOL_OUTPUT`], as when the user expands the
//! call. The call's [`super::ToolCallUpdate::display`] and `raw_input` come
//! as before, so a client draws the call without fetching. A daemon does
//! this once it names [`super::DaemonFeature::DeferredToolOutput`]; one that
//! does not ignores the opt-in and sends every item whole.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{SessionId, ToolContent, ToolOutputRef};

/// Read deferred tool output items by their [`ToolOutputRef`]s, as the
/// events that deferred them would have carried them. The daemon reads a
/// session as it follows it: one it has loaded, or one a subagent run under
/// way writes, from its stream; a saved one from its file, without loading
/// it, as [`super::SESSION_HISTORY`] does. Before it sends any item, it
/// looks up every ref asked: one it no longer holds, or does not know, as
/// from another session, fails the call with
/// [`crate::ErrorCode::ToolOutputGone`], naming every such ref. Empty
/// `items` is [`crate::ErrorCode::InvalidParams`]. A daemon that does not
/// name
/// [`super::DaemonFeature::DeferredToolOutput`] answers
/// [`crate::ErrorCode::MethodNotFound`].
pub const SESSION_TOOL_OUTPUT: &str = "rho/session/tool_output";

/// Which tool output a subscription or history page leaves for
/// [`SESSION_TOOL_OUTPUT`]: each `text`, `image`, or `diff` item of a
/// finished tool call's content whose JSON takes at least `min_bytes` comes
/// as a [`ToolContent::Deferred`] in its place, in any update that carries
/// it; the daemon may send an item whole when its placeholder would be no
/// smaller. A call still running sends its content whole, since its next
/// update may change it. Other items,
/// which a client needs to draw the call, such as a [`ToolContent::Surface`]
/// or a [`ToolContent::Terminal`], always come whole. A
/// [`super::ReplayWindow`] or a page's `max_bytes`, and the comparison that
/// picks a resume over a windowed reset, count each event as it is sent, a
/// deferred item at the size of its placeholder, so a window holds more of
/// the conversation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ToolOutputDeferral {
    pub min_bytes: u64,
}

impl ToolOutputDeferral {
    /// Defers items of at least `min_bytes`.
    pub fn new(min_bytes: u64) -> Self {
        Self { min_bytes }
    }
}

/// What a [`ToolContent::Deferred`] carries in place of an item: what kind
/// of item it was, its size, and the ref to fetch it by.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct DeferredItem {
    pub kind: DeferredKind,
    /// The item's size as JSON, as its event would have carried it.
    pub bytes: u64,
    /// Fetches the item with [`SESSION_TOOL_OUTPUT`].
    pub item: ToolOutputRef,
}

impl DeferredItem {
    /// A `kind` item of `bytes`, fetched by `item`.
    pub fn new(kind: DeferredKind, bytes: u64, item: ToolOutputRef) -> Self {
        Self { kind, bytes, item }
    }
}

/// What a [`ToolContent::Deferred`] item stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum DeferredKind {
    Text,
    Image,
    Diff,
    /// A value a newer daemon sends that this crate does not know; daemons
    /// never send it.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// Params of [`SESSION_TOOL_OUTPUT`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionToolOutputParams {
    pub session: SessionId,
    /// The items to read, by the refs the session's
    /// [`ToolContent::Deferred`] items carried, at least one. A ref asked
    /// twice is answered twice. On a slow link, ask for one at a time: an
    /// answer may take up to a message.
    pub items: Vec<ToolOutputRef>,
}

impl SessionToolOutputParams {
    /// Builds it from each of its fields.
    pub fn new(session: SessionId, items: Vec<ToolOutputRef>) -> Self {
        Self { session, items }
    }
}

/// Result of [`SESSION_TOOL_OUTPUT`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionToolOutputResponse {
    /// The items asked for, in the order asked, as many as fit in one
    /// message ([`crate::MAX_LINE_BYTES`]) and at least one: a client asks
    /// again for the rest. So only the first ref asked can be too large for
    /// a message alone, which its [`super::DeferredItem::bytes`] shows
    /// beforehand: that fails the call with
    /// [`crate::ErrorCode::InternalError`], unless a ref is gone, which
    /// fails it first. Skip it and ask for the rest.
    pub items: Vec<ToolOutputItem>,
}

impl SessionToolOutputResponse {
    /// Builds it from each of its fields.
    pub fn new(items: Vec<ToolOutputItem>) -> Self {
        Self { items }
    }
}

/// One item a [`SESSION_TOOL_OUTPUT`] answer carries: the item, whole, by
/// the ref it was asked for by.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ToolOutputItem {
    pub item: ToolOutputRef,
    pub content: ToolContent,
}

impl ToolOutputItem {
    /// `content`, asked for by `item`.
    pub fn new(item: ToolOutputRef, content: ToolContent) -> Self {
        Self { item, content }
    }
}

/// `data` of [`crate::ErrorCode::ToolOutputGone`]: the refs the call asked
/// for that the daemon no longer holds or does not know. It sent none of
/// the call's items.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ToolOutputGone {
    pub items: Vec<ToolOutputRef>,
}

impl ToolOutputGone {
    /// `items` are gone.
    pub fn new(items: Vec<ToolOutputRef>) -> Self {
        Self { items }
    }
}
