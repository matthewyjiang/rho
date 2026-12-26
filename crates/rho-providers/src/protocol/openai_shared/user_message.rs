//! User messages of both OpenAI protocols, written into the request from the
//! conversation's own payloads.

use serde::{Serialize, Serializer};
use serde_json::{json, Value};

use super::convert::render_tool_call;
use crate::protocol::shared_content::{DataUrl, Filled, UserContent, UserPart};

/// How a protocol spells the parts of a user message.
#[derive(Clone, Copy, Debug)]
pub(crate) enum PartFormat {
    ChatCompletions,
    Responses,
}

/// The `content` array of one user message.
pub(crate) struct UserParts<'a> {
    pub(crate) content: &'a UserContent,
    pub(crate) format: PartFormat,
}

impl Serialize for UserParts<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.content.parts().map(|part| OpenAiPart {
            part,
            format: self.format,
        }))
    }
}

struct OpenAiPart<'a> {
    part: UserPart<'a>,
    format: PartFormat,
}

impl OpenAiPart<'_> {
    fn text<S: Serializer>(&self, text: &str, serializer: S) -> Result<S::Ok, S::Error> {
        let kind = match self.format {
            PartFormat::ChatCompletions => "text",
            PartFormat::Responses => "input_text",
        };
        let part = json!({ "type": kind, "text": Value::Null });
        Filled::new(&part, "text", text).serialize(serializer)
    }
}

impl Serialize for OpenAiPart<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match &self.part {
            UserPart::Text(text) => self.text(text, serializer),
            UserPart::ToolCall(call) => self.text(&render_tool_call(call), serializer),
            UserPart::Image(image) => match self.format {
                PartFormat::ChatCompletions => {
                    let part = json!({ "type": "image_url", "image_url": Value::Null });
                    let url = json!({ "url": Value::Null });
                    let data = DataUrl(image);
                    let url = Filled::new(&url, "url", &data);
                    Filled::new(&part, "image_url", &url).serialize(serializer)
                }
                PartFormat::Responses => {
                    let part = json!({ "type": "input_image", "image_url": Value::Null });
                    Filled::new(&part, "image_url", &DataUrl(image)).serialize(serializer)
                }
            },
        }
    }
}
