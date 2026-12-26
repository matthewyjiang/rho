//! Conversation content that a request sends without copying it.
//!
//! Every request carries the whole conversation, screenshots and tool output
//! included, so a copy of them per request is most of a session's memory.
//! [`Message`] payloads are reference counted: the types here keep a payload
//! and write its text straight into the encoded body. They own no borrowed
//! data, so a converted request can also outlive the history it came from.

use std::{borrow::Cow, ops::Deref, sync::Arc};

use serde::{ser::SerializeMap, Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

use crate::model::{
    AbortedAssistant, AssistantMessage, ContentBlock, ImageContent, Message, ReasoningShift,
    ToolCall, ToolResult, WireMessage,
};

/// [`WireMessage`] with its large payloads as handles a request can keep.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum WireEntry<'a> {
    System(&'a str),
    User(UserContent),
    Assistant(&'a [ContentBlock]),
    EnrichedAssistant(&'a AssistantMessage),
    AbortedAssistant(&'a AbortedAssistant),
    /// Converters send [`ToolResult::images`] as [`UserContent::ToolImages`],
    /// never from here.
    ToolResult(Arc<ToolResult>),
    ReasoningShift(&'a ReasoningShift),
}

impl<'a> From<&'a Message> for WireEntry<'a> {
    fn from(message: &'a Message) -> Self {
        match message {
            Message::System(text) => Self::System(text),
            Message::User(blocks) | Message::BoundaryInput(blocks) => {
                Self::User(UserContent::Blocks(Arc::clone(blocks)))
            }
            // The SDK writes these as user text of their own.
            Message::CompactionSummary(_) | Message::ModelContext(_) => {
                let WireMessage::User(blocks) = message.wire() else {
                    unreachable!("summaries and context are sent as the user");
                };
                Self::User(UserContent::Blocks(blocks.into_owned().into()))
            }
            Message::Assistant(blocks) => Self::Assistant(blocks),
            Message::EnrichedAssistant(message) => Self::EnrichedAssistant(message),
            Message::AbortedAssistant(message) => Self::AbortedAssistant(message),
            Message::ToolResult(result) => Self::ToolResult(Arc::clone(result)),
            Message::ReasoningShift(shift) => Self::ReasoningShift(shift),
        }
    }
}

/// The content of one user-role message.
#[derive(Clone, Debug)]
pub(crate) enum UserContent {
    Blocks(Arc<[ContentBlock]>),
    /// The images of a tool result behind a label that attributes them; see
    /// [`super::tool_images`].
    ToolImages(Arc<ToolResult>),
}

/// One piece of [`UserContent`], in wire order.
pub(crate) enum UserPart<'a> {
    Text(Cow<'a, str>),
    Image(SharedImage),
    ToolCall(&'a ToolCall),
}

impl UserContent {
    pub(crate) fn parts(&self) -> impl Iterator<Item = UserPart<'_>> {
        let (label, blocks, images) = match self {
            Self::Blocks(blocks) => (None, &blocks[..], 0),
            Self::ToolImages(result) => (
                Some(super::tool_images::label(&result.id)),
                &[][..],
                result.images.len(),
            ),
        };
        let image = |index| {
            UserPart::Image(SharedImage {
                owner: self.clone(),
                index,
            })
        };
        label
            .map(|label| UserPart::Text(label.into()))
            .into_iter()
            .chain(
                blocks
                    .iter()
                    .enumerate()
                    .map(move |(index, block)| match block {
                        ContentBlock::Text(text) => UserPart::Text(text.into()),
                        ContentBlock::Image(_) => image(index),
                        ContentBlock::ToolCall(call) => UserPart::ToolCall(call),
                    }),
            )
            .chain((0..images).map(image))
    }
}

/// Requests of one session share their payloads, so this rarely looks at the
/// content itself.
impl PartialEq for UserContent {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Blocks(a), Self::Blocks(b)) => Arc::ptr_eq(a, b) || a == b,
            (Self::ToolImages(a), Self::ToolImages(b)) => {
                Arc::ptr_eq(a, b) || (a.id == b.id && a.images == b.images)
            }
            (Self::Blocks(_), Self::ToolImages(_)) | (Self::ToolImages(_), Self::Blocks(_)) => {
                false
            }
        }
    }
}

/// An image inside a conversation payload; only [`UserContent::parts`] makes
/// one.
#[derive(Clone, Debug)]
pub(crate) struct SharedImage {
    owner: UserContent,
    index: usize,
}

impl Deref for SharedImage {
    type Target = ImageContent;

    fn deref(&self) -> &ImageContent {
        match &self.owner {
            UserContent::Blocks(blocks) => match &blocks[self.index] {
                ContentBlock::Image(image) => image,
                ContentBlock::Text(_) | ContentBlock::ToolCall(_) => {
                    unreachable!("a shared image points at an image block")
                }
            },
            UserContent::ToolImages(result) => &result.images[self.index],
        }
    }
}

/// A string field of a request that may be text the conversation holds.
#[derive(Clone, Debug)]
pub(crate) enum SharedText {
    Owned(String),
    /// [`ImageContent::data`].
    ImageData(SharedImage),
    /// [`ToolResult::content`].
    ToolOutput(Arc<ToolResult>),
}

impl Deref for SharedText {
    type Target = str;

    fn deref(&self) -> &str {
        match self {
            Self::Owned(text) => text,
            Self::ImageData(image) => &image.data,
            Self::ToolOutput(result) => &result.content,
        }
    }
}

impl PartialEq for SharedText {
    fn eq(&self, other: &Self) -> bool {
        **self == **other
    }
}

impl From<String> for SharedText {
    fn from(text: String) -> Self {
        Self::Owned(text)
    }
}

impl From<&str> for SharedText {
    fn from(text: &str) -> Self {
        Self::Owned(text.into())
    }
}

impl Serialize for SharedText {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self)
    }
}

impl<'de> Deserialize<'de> for SharedText {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(Self::Owned)
    }
}

/// An image as the `data:` URL both OpenAI protocols take.
pub(crate) struct DataUrl<'a>(pub(crate) &'a ImageContent);

impl Serialize for DataUrl<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(&format_args!(
            "data:{};base64,{}",
            self.0.mime_type, self.0.data
        ))
    }
}

/// `object` with the member `key` written from `value` instead of the
/// placeholder it holds there.
///
/// The members keep the order they have in `object`, which prompt caches
/// depend on and which follows serde_json's `preserve_order` feature.
pub(crate) struct Filled<'a, T: ?Sized> {
    object: &'a Value,
    key: &'static str,
    value: &'a T,
}

impl<'a, T: Serialize + ?Sized> Filled<'a, T> {
    pub(crate) fn new(object: &'a Value, key: &'static str, value: &'a T) -> Self {
        debug_assert!(object.get(key).is_some(), "no placeholder for {key}");
        Self { object, key, value }
    }
}

impl<T: Serialize + ?Sized> Serialize for Filled<'_, T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let Some(members) = self.object.as_object() else {
            return Err(serde::ser::Error::custom("a request object must be a map"));
        };
        let mut map = serializer.serialize_map(Some(members.len()))?;
        for (key, value) in members {
            if key == self.key {
                map.serialize_entry(key, self.value)?;
            } else {
                map.serialize_entry(key, value)?;
            }
        }
        map.end()
    }
}

#[cfg(test)]
#[path = "shared_content_tests.rs"]
mod tests;
