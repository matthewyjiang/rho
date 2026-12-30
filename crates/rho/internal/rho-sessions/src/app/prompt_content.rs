//! A prompt's content blocks as the user input its turn runs: the one
//! conversion behind the daemon's `rho/session/prompt` and ACP's
//! `session/prompt` (#1670), and behind a steer's attachments.
//!
//! Text and images stay typed, once each image's bytes check out.
//! Resources, resource links, and blocks rho cannot read become fenced
//! text, labelled with their kind and URI, so the model still sees them.
//! Context blocks, which the client adds and the person did not write, are
//! kept apart: only the model gets them, never the saved message.

use base64::Engine as _;
use rho_protocol::ContentBlock;
use rho_sdk::{
    model::{self, ImageContent},
    UserInput,
};
use rho_tools::MAX_IMAGE_FILE_BYTES;

use rho_other_agents::context_fence::fence_context;

/// Why a prompt's content cannot start a turn, or a steer's attachments
/// cannot join it. The client sent it, so callers answer it as invalid
/// params. `index` is the block's position in the prompt, or in the steer's
/// attachments, from 0.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum InvalidPrompt {
    #[error("a prompt needs at least one content block besides context")]
    Empty,
    #[error("content block {index}: image data is not valid base64")]
    ImageNotBase64 { index: usize },
    /// The limit pasted and previewed images have (`MAX_IMAGE_FILE_BYTES`).
    #[error(
        "content block {index}: image is {bytes} bytes, over the {MAX_IMAGE_FILE_BYTES} byte image limit"
    )]
    ImageTooLarge { index: usize, bytes: usize },
    #[error("content block {index}: image is not a PNG, JPEG, GIF, or WebP")]
    ImageUnrecognized { index: usize },
    #[error("content block {index}: image is declared {declared} but its data is {actual}")]
    ImageMismatch {
        index: usize,
        declared: String,
        actual: &'static str,
    },
    /// A steer attaches images, resources and resource links; its text goes
    /// in its own field, and context only in a prompt.
    #[error("content block {index}: a steer attaches only images, resources and resource links")]
    NotAnAttachment { index: usize },
}

/// A prompt's content as its turn runs it: the person's message, and the
/// context the client added for the model alone.
#[derive(Debug, PartialEq)]
pub struct Prompt {
    /// What the person sent: the message the session saves and shows.
    pub person: UserInput,
    pub context: PromptContext,
}

/// A prompt's context blocks, in order. They reach a turn's model only
/// through [`Self::before`], never its saved message.
#[derive(Clone, Debug, Default, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct PromptContext(Vec<String>);

impl PromptContext {
    pub fn about(
        about: &rho_protocol::PromptAbout,
        input: &UserInput,
    ) -> Result<UserInput, String> {
        Ok(match rho_bot::AboutText::of(about)? {
            rho_bot::AboutText::Reply { before } => Self::of(before).before(input.clone()),
            rho_bot::AboutText::Reaction { model, .. } => UserInput::text(model),
        })
    }

    /// Context of one block, `text`, which the daemon adds itself.
    pub fn of(text: impl Into<String>) -> Self {
        Self(vec![text.into()])
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// This context after `earlier`'s, which no turn sent yet, leaving out
    /// the blocks of `earlier` this one repeats.
    pub fn after(self, mut earlier: Self) -> Self {
        earlier.0.retain(|text| !self.0.contains(text));
        earlier.0.extend(self.0);
        earlier
    }

    /// `model`, the input a turn sends, after this context.
    pub fn before(&self, model: UserInput) -> UserInput {
        if self.0.is_empty() {
            return model;
        }
        let blocks = self
            .0
            .iter()
            .cloned()
            .map(model::ContentBlock::Text)
            .chain(model.blocks().iter().cloned())
            .collect();
        UserInput::content(blocks).expect("context blocks keep the input non-empty")
    }
}

impl Prompt {
    /// The prompt `blocks` make. Refuses one with nothing but context,
    /// which must not start a run, and an image whose data is not the PNG,
    /// JPEG, GIF, or WebP its `mime_type` declares, which a provider would
    /// refuse mid-turn.
    pub fn parse(blocks: &[ContentBlock]) -> Result<Self, InvalidPrompt> {
        let mut person = Vec::with_capacity(blocks.len());
        let mut context = Vec::new();
        for (index, block) in blocks.iter().enumerate() {
            match block {
                ContentBlock::Context { text } => context.push(text.clone()),
                block => person.push(model_block(index, block)?),
            }
        }
        // A prompt with no message is the only one it refuses.
        let person = UserInput::content(person).map_err(|_| InvalidPrompt::Empty)?;
        Ok(Self {
            person,
            context: PromptContext(context),
        })
    }
}

/// A steer's message: `text`, unless empty, then `attachments`, each
/// checked and shown to the model as a prompt's block is. An error's
/// `index` is the attachment's position, from 0. Without attachments, the
/// message is `text` as sent.
pub fn steer_input(text: String, attachments: &[ContentBlock]) -> Result<UserInput, InvalidPrompt> {
    if attachments.is_empty() {
        return Ok(UserInput::text(text));
    }
    let text = (!text.is_empty()).then(|| model::ContentBlock::Text(text));
    let mut blocks = Vec::with_capacity(1 + attachments.len());
    blocks.extend(text);
    for (index, block) in attachments.iter().enumerate() {
        match block {
            ContentBlock::Image { .. }
            | ContentBlock::Resource { .. }
            | ContentBlock::ResourceLink { .. } => blocks.push(model_block(index, block)?),
            _ => return Err(InvalidPrompt::NotAnAttachment { index }),
        }
    }
    Ok(UserInput::content(blocks).expect("a steer with attachments has blocks"))
}

/// Block `index` of the person's message as the model gets it.
fn model_block(index: usize, block: &ContentBlock) -> Result<model::ContentBlock, InvalidPrompt> {
    Ok(match block {
        ContentBlock::Text { text } => model::ContentBlock::Text(text.clone()),
        ContentBlock::Image { mime_type, data } => {
            model::ContentBlock::Image(image(index, mime_type, data)?)
        }
        ContentBlock::Resource { uri, text } => {
            model::ContentBlock::Text(fence_context("resource", uri, text))
        }
        ContentBlock::ResourceLink {
            uri,
            name,
            description,
        } => {
            let body = description.as_deref().unwrap_or(name);
            model::ContentBlock::Text(fence_context("resource", uri, body))
        }
        // `Unknown`, and the blocks of a newer protocol (`ContentBlock` is
        // non-exhaustive): the model still learns something was there.
        _ => model::ContentBlock::Text(fence_context("context", "unsupported", "")),
    })
}

/// Image block `index`, once its bytes are an image of the declared type
/// within the image limit.
fn image(index: usize, mime_type: &str, data: &str) -> Result<ImageContent, InvalidPrompt> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data)
        .map_err(|_| InvalidPrompt::ImageNotBase64 { index })?;
    if bytes.len() as u64 > MAX_IMAGE_FILE_BYTES {
        return Err(InvalidPrompt::ImageTooLarge {
            index,
            bytes: bytes.len(),
        });
    }
    let actual = ImageContent::mime_type_from_bytes(&bytes)
        .ok_or(InvalidPrompt::ImageUnrecognized { index })?;
    if !mime_type.eq_ignore_ascii_case(actual) {
        return Err(InvalidPrompt::ImageMismatch {
            index,
            declared: mime_type.to_owned(),
            actual,
        });
    }
    Ok(ImageContent {
        data: data.to_owned(),
        mime_type: actual.to_owned(),
    })
}

/// The text of a message of `blocks`, as its model reads it: its text
/// blocks, a line apart.
pub fn text_of(blocks: &[model::ContentBlock]) -> String {
    blocks
        .iter()
        .filter_map(|block| match block {
            model::ContentBlock::Text(text) => Some(text.as_str()),
            model::ContentBlock::Image(_) | model::ContentBlock::ToolCall(_) => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
#[path = "prompt_content_tests.rs"]
mod tests;
