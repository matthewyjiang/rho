//! Discord's ids, each kind a type of its own. Parsed as the numbers they
//! are, so no text from outside gets into a request's path.

use std::{fmt, str::FromStr};

use serde::{de, Deserialize, Deserializer, Serialize, Serializer};

use crate::paths::BotPlace;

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

impl MessageId {
    /// When it was written, in unix milliseconds, which its first 42 bits
    /// count from 2015 on.
    pub(super) fn written_ms(self) -> u64 {
        const DISCORDS_FIRST: u64 = 1_420_070_400_000;
        DISCORDS_FIRST + (self.0 >> 22)
    }
}

impl ChannelId {
    /// The bot's place there.
    pub(crate) fn place(self) -> BotPlace {
        BotPlace::Channel(self.0)
    }
}
