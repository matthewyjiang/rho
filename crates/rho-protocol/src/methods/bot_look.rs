//! A bot's drawing, independent of the client's renderer.

use schemars::JsonSchema;
use serde::{de::Error, Deserialize, Deserializer, Serialize};
use serde_json::Value;

/// The drawing a client shows as the bot. Protocol minors may add faces.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum BotFace {
    #[default]
    Chat,
    Cat,
    Bunny,
    Cloud,
    Shield,
    Sprout,
    /// A face a newer daemon sends; draw [`Self::Chat`] for it.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// Draw the bot's face instead for an unknown shape, and use flat for an
/// unknown material. The daemon need not know either id.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BotLook {
    pub shape: LookId,
    pub material: LookId,
    pub body: LookColor,
    pub eyes: LookColor,
    pub depth: LookDepth,
}

impl BotLook {
    pub fn new(
        shape: LookId,
        body: LookColor,
        eyes: LookColor,
        material: LookId,
        depth: LookDepth,
    ) -> Self {
        Self {
            shape,
            material,
            body,
            eyes,
            depth,
        }
    }

    /// The face to send alongside this look for clients that can't draw it.
    pub fn face(&self) -> BotFace {
        match self.shape.as_str() {
            "cat" => BotFace::Cat,
            "bunny" => BotFace::Bunny,
            "cloud" => BotFace::Cloud,
            "shield" => BotFace::Shield,
            "sprout" => BotFace::Sprout,
            _ => BotFace::Chat,
        }
    }
}

/// A shape or material id: 1 to 32 lowercase ASCII letters, digits or hyphens.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
#[serde(try_from = "String")]
#[schemars(extend("pattern" = "^[a-z0-9-]{1,32}$"))]
pub struct LookId(String);

impl LookId {
    pub fn parse(id: &str) -> Result<Self, &'static str> {
        Self::try_from(id.to_owned())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for LookId {
    type Error = &'static str;

    fn try_from(id: String) -> Result<Self, Self::Error> {
        if (1..=32).contains(&id.len())
            && id
                .bytes()
                .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'-'))
        {
            Ok(Self(id))
        } else {
            Err("expected 1 to 32 characters from a-z, 0-9 and -")
        }
    }
}

/// An opaque RGB colour in lowercase `#rrggbb` notation.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
#[serde(try_from = "String")]
#[schemars(extend("pattern" = "^#[0-9a-f]{6}$"))]
pub struct LookColor(String);

impl LookColor {
    pub fn parse(colour: &str) -> Result<Self, &'static str> {
        Self::try_from(colour.to_owned())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for LookColor {
    type Error = &'static str;

    fn try_from(colour: String) -> Result<Self, Self::Error> {
        if colour.len() == 7
            && colour.starts_with('#')
            && colour[1..]
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        {
            Ok(Self(colour))
        } else {
            Err("expected a lowercase #rrggbb colour")
        }
    }
}

/// Body depth from 3 through 8. Start a new look at 6.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, JsonSchema)]
#[non_exhaustive]
pub struct LookDepth(#[schemars(range(min = 3, max = 8))] u8);

impl LookDepth {
    pub fn new(value: u8) -> Result<Self, &'static str> {
        match value {
            3..=8 => Ok(Self(value)),
            _ => Err("expected a whole number from 3 to 8"),
        }
    }

    pub fn get(self) -> u8 {
        self.0
    }
}

impl<'de> Deserialize<'de> for LookDepth {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        let value = u8::deserialize(de)
            .map_err(|_| D::Error::custom("expected a whole number from 3 to 8"))?;
        Self::new(value).map_err(D::Error::custom)
    }
}

pub(super) fn requested<'de, D: Deserializer<'de>>(de: D) -> Result<Option<BotLook>, D::Error> {
    match Value::deserialize(de)? {
        Value::Null => Ok(None),
        look => given(look).map(Some).map_err(D::Error::custom),
    }
}

/// The look in a request; the error names its part that is wrong.
pub(super) fn given<'de, D: Deserializer<'de>>(de: D) -> Result<BotLook, D::Error> {
    match Value::deserialize(de)? {
        object @ Value::Object(_) => {
            serde_path_to_error::deserialize(object).map_err(D::Error::custom)
        }
        _ => Err(D::Error::custom("expected look to be an object")),
    }
}

pub(super) fn received<'de, D: Deserializer<'de>>(de: D) -> Result<Option<BotLook>, D::Error> {
    // Consume the entire field first: a newer daemon may allow a wider range.
    match Value::deserialize(de)? {
        object @ Value::Object(_) => Ok(BotLook::deserialize(object).ok()),
        _ => Ok(None),
    }
}

#[cfg(test)]
#[path = "bot_look_tests.rs"]
mod tests;
