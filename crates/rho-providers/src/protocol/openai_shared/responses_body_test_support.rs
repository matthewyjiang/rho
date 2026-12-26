//! Lets tests write and read Responses bodies as plain JSON.

use serde_json::Value;

use super::{InputItem, ResponsesBody};
use crate::{model::ContentBlock, protocol::shared_content::UserContent};

impl From<Value> for ResponsesBody {
    fn from(body: Value) -> Self {
        let Value::Object(mut members) = body else {
            panic!("a Responses body is an object");
        };
        let input = match members.get_mut("input").map(Value::take) {
            Some(Value::Array(items)) => items.into_iter().map(InputItem::parse).collect(),
            None => Vec::new(),
            Some(input) => panic!("input is an array, not {input}"),
        };
        Self::new(members, input)
    }
}

impl ResponsesBody {
    pub(crate) fn json(&self) -> Value {
        serde_json::to_value(self).unwrap()
    }
}

impl InputItem {
    /// The item that lowering makes where it can be told from the JSON: text
    /// messages of the user share their content.
    pub(crate) fn parse(item: Value) -> Self {
        let text = |part: &Value| {
            (part["type"] == "input_text")
                .then(|| {
                    part["text"]
                        .as_str()
                        .map(|text| ContentBlock::Text(text.into()))
                })
                .flatten()
        };
        let blocks = (item["role"] == "user")
            .then(|| item["content"].as_array()?.iter().map(text).collect())
            .flatten();
        match blocks {
            Some(blocks) => Self::User(UserContent::Blocks(blocks)),
            None => item.into(),
        }
    }

    pub(crate) fn json(&self) -> Value {
        serde_json::to_value(self).unwrap()
    }
}

impl PartialEq<Value> for InputItem {
    fn eq(&self, other: &Value) -> bool {
        self.json() == *other
    }
}
