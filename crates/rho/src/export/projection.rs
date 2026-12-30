//! The only display data available to shareable formats. In particular,
//! borrowing a whole Message would also expose provider and reasoning state.

use std::{borrow::Cow, collections::HashMap};

use base64::{engine::general_purpose::STANDARD, Engine as _};
use rho_sdk::model::{ContentBlock, ImageContent, SemanticMessage, ToolCall, ToolResult};
use serde::Serialize;

use super::{SessionExport, TranscriptOptions};
use rho_sessions::display_transcript::{DisplayRow, DisplayTranscript};

#[derive(Serialize)]
pub(super) struct Transcript<'a> {
    pub title: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_at: Option<u64>,
    pub messages: Vec<Entry<'a>>,
}

#[derive(Serialize, PartialEq, Eq)]
pub(super) enum Role {
    User,
    Assistant,
    Tool,
    Notice,
}

#[derive(Serialize)]
pub(super) struct Entry<'a> {
    pub role: Role,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timestamp: Option<u64>,
    pub blocks: Vec<Block<'a>>,
}

#[derive(Serialize)]
pub(super) enum Block<'a> {
    Text(Cow<'a, str>),
    Image(Attachment<'a>),
    Tool {
        call: Option<&'a ToolCall>,
        result: Option<Output<'a>>,
    },
    Notice(String),
    Aborted,
}

#[derive(Serialize)]
pub(super) struct Output<'a> {
    pub id: &'a str,
    pub status: &'static str,
    pub content: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timestamp: Option<u64>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<Attachment<'a>>,
}

impl<'a> Output<'a> {
    fn new(result: &'a ToolResult, timestamp: Option<u64>, options: TranscriptOptions) -> Self {
        Self {
            id: &result.id,
            status: if result.is_interrupted() {
                "interrupted"
            } else if result.is_failure() {
                "error"
            } else {
                "ok"
            },
            content: &result.content,
            timestamp,
            images: if options.images {
                result.images.iter().map(Attachment::new).collect()
            } else {
                Vec::new()
            },
        }
    }
}

#[derive(Serialize)]
pub(super) enum Attachment<'a> {
    Raster(&'a ImageContent),
    Unsupported,
}

impl<'a> Attachment<'a> {
    fn new(image: &'a ImageContent) -> Self {
        match STANDARD.decode(&image.data) {
            Ok(bytes)
                if ImageContent::mime_type_from_bytes(&bytes) == Some(image.mime_type.as_str()) =>
            {
                Self::Raster(image)
            }
            _ => Self::Unsupported,
        }
    }
}

impl<'a> Transcript<'a> {
    pub fn new(export: &'a SessionExport, options: TranscriptOptions) -> Self {
        let mut messages: Vec<Entry<'a>> = Vec::new();
        // Match only earlier calls, once each. Reused IDs must not replay a
        // previous result or swallow a second, unpaired output.
        let mut pending: HashMap<&str, (usize, usize)> = HashMap::new();
        for entry in &export.messages {
            let timestamp = entry.timestamp.filter(|_| options.timestamps);
            let semantic = entry.message.semantic();
            let aborted = matches!(semantic, SemanticMessage::AbortedAssistant(_));
            let (role, content) = match semantic {
                SemanticMessage::User(content) => (Role::User, content),
                SemanticMessage::Assistant(content) => (Role::Assistant, content),
                SemanticMessage::EnrichedAssistant(message) => {
                    (Role::Assistant, message.content.as_slice())
                }
                SemanticMessage::AbortedAssistant(message) => {
                    (Role::Assistant, message.content.as_slice())
                }
                SemanticMessage::ToolResult(result) if options.tools => {
                    let output = Output::new(result, timestamp, options);
                    if let Some((row, block)) = pending.remove(result.id.as_str()) {
                        let Block::Tool { result, .. } = &mut messages[row].blocks[block] else {
                            unreachable!("pending indexes only tool calls")
                        };
                        *result = Some(output);
                    } else {
                        messages.push(Entry {
                            role: Role::Tool,
                            timestamp: None,
                            blocks: vec![Block::Tool {
                                call: None,
                                result: Some(output),
                            }],
                        });
                    }
                    continue;
                }
                SemanticMessage::System(text) => {
                    // Only the host's display cards, never a system prompt.
                    if let Some(mut display) = DisplayTranscript::from_display(text) {
                        display.0.retain_mut(|row| match row {
                            DisplayRow::Compaction(_)
                            | DisplayRow::Handoff { .. }
                            | DisplayRow::InstructionsUpdated => true,
                            DisplayRow::Notice(text) => {
                                if options.tools && !options.images {
                                    if let Some((title, body)) = text.split_once('\n') {
                                        let body =
                                            super::markdown::without_images(Cow::Borrowed(body));
                                        *text = format!("{title}\n{body}");
                                    }
                                }
                                options.tools
                            }
                            DisplayRow::Notification(row) => {
                                if options.tools && !options.images {
                                    let body = std::mem::take(&mut row.card.body);
                                    row.card.body =
                                        super::markdown::without_images(Cow::Owned(body))
                                            .into_owned();
                                }
                                options.tools
                            }
                        });
                        if display.0.is_empty() {
                            continue;
                        }
                        messages.push(Entry {
                            role: Role::Notice,
                            timestamp,
                            blocks: vec![Block::Notice(display.plain_text())],
                        });
                    }
                    continue;
                }
                SemanticMessage::BoundaryInput(_)
                | SemanticMessage::ToolResult(_)
                | SemanticMessage::CompactionSummary(_)
                | SemanticMessage::ModelContext(_)
                | SemanticMessage::ReasoningShift(_) => continue,
            };
            let mut blocks = Vec::new();
            let mut content = content.iter().peekable();
            while let Some(block) = content.next() {
                blocks.push(match block {
                    ContentBlock::Text(text) => {
                        // Providers can split a single code fence or image reference across text blocks.
                        let mut text = Cow::Borrowed(text.as_str());
                        if role == Role::Assistant {
                            while let Some(ContentBlock::Text(next)) = content.peek() {
                                text.to_mut().push_str(next);
                                content.next();
                            }
                        }
                        if !options.images {
                            text = super::markdown::without_images(text);
                        }
                        if text.trim().is_empty() {
                            continue;
                        }
                        Block::Text(text)
                    }
                    ContentBlock::Image(image) if options.images => {
                        Block::Image(Attachment::new(image))
                    }
                    ContentBlock::ToolCall(call) if options.tools => {
                        pending.insert(&call.id, (messages.len(), blocks.len()));
                        Block::Tool {
                            call: Some(call),
                            result: None,
                        }
                    }
                    ContentBlock::Image(_) | ContentBlock::ToolCall(_) => continue,
                });
            }
            if role == Role::User && blocks.is_empty() {
                blocks.push(Block::Text(Cow::Borrowed("[Content omitted]")));
            }
            if aborted {
                blocks.push(Block::Aborted);
            }
            if !blocks.is_empty() {
                messages.push(Entry {
                    role,
                    timestamp,
                    blocks,
                });
            }
        }
        Self {
            title: export.title.as_deref().unwrap_or("rho session"),
            created_at: options.timestamps.then_some(export.created_at),
            messages,
        }
    }
}
