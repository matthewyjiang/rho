//! Discord's ids, each kind a type of its own. Parsed as the numbers they
//! are, so no text from outside gets into a request's path.

use std::{fmt, str::FromStr};

use serde::{de, Deserialize, Deserializer, Serialize, Serializer};

/// An id's type: written as a string, as Discord does, since JSON readers
/// lose digits of a number that long.
macro_rules! ids {
    ($($(#[$doc:meta])* $name:ident),+ $(,)?) => {$(
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub(crate) struct $name(pub(super) u64);

        impl fmt::Display for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.0.fmt(formatter)
            }
        }

        impl FromStr for $name {
            type Err = std::num::ParseIntError;

            fn from_str(text: &str) -> Result<Self, Self::Err> {
                text.parse().map(Self)
            }
        }

        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.collect_str(self)
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                String::deserialize(deserializer)?.parse().map_err(de::Error::custom)
            }
        }
    )+};
}

ids! {
    /// An app, of which the bot is the account.
    ApplicationId,
    /// A person's or a bot's account.
    AccountId,
    ServerId,
    /// A channel, or a thread, which Discord keeps as one.
    ChannelId,
    /// Rises with the time it was written, across all channels.
    MessageId,
    RoleId,
}

/// The first message of Unix time 0 for Discord, 2015, in milliseconds.
const EPOCH_MS: u64 = 1_420_070_400_000;

impl MessageId {
    /// When it was written, in Unix milliseconds.
    pub(super) fn at_ms(self) -> i64 {
        i64::try_from((self.0 >> 22) + EPOCH_MS).unwrap_or(i64::MAX)
    }
}
