use std::fmt;

use base64::{engine::general_purpose::STANDARD, Engine as _};
use schemars::JsonSchema;
use serde::{de::Error, Deserialize, Deserializer, Serialize, Serializer};

/// A 256 × 256 PNG, at most 384 KiB, sent as standard base64. The wire
/// type checks the size; the daemon checks the image before saving it.
#[derive(Clone, PartialEq, Eq, JsonSchema)]
#[schemars(with = "String", extend("maxLength" = 524288))]
#[non_exhaustive]
pub struct BotPicture(Vec<u8>);

impl BotPicture {
    /// Room for 256 KiB of RGBA pixels plus PNG overhead.
    pub const MAX_BYTES: usize = 384 * 1024;

    pub fn new(bytes: Vec<u8>) -> Result<Self, String> {
        if bytes.len() > Self::MAX_BYTES {
            return Err(format!(
                "bot picture is {} bytes; the limit is 384 KiB",
                bytes.len()
            ));
        }
        Ok(Self(bytes))
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

impl fmt::Debug for BotPicture {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "BotPicture({} bytes)", self.0.len())
    }
}

impl Serialize for BotPicture {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&STANDARD.encode(&self.0))
    }
}

impl<'de> Deserialize<'de> for BotPicture {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        let encoded = String::deserialize(de)?;
        let bytes = STANDARD
            .decode(encoded)
            .map_err(|_| D::Error::custom("expected a base64 bot picture"))?;
        Self::new(bytes).map_err(D::Error::custom)
    }
}

#[cfg(test)]
#[path = "bot_picture_tests.rs"]
mod tests;
