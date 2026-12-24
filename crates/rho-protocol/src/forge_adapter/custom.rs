//! Actions a forge has that rho's own `comment`, `ready`, `draft` and
//! `merge` can't say, such as a merge the forge makes once its pipeline
//! passes. The adapter names and describes each, rho carries it to clients
//! and back, and only the adapter knows what it does.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{answer::null_as_default, PullRequestState, Timestamp};

/// The group whose actions a client shows with rho's own merge methods, as
/// one merge control.
pub const MERGE_GROUP: &str = "merge";

/// An action `describe` offers, in `custom_actions`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct CustomAction {
    /// The adapter's own name for it, which rho sends back to `act`.
    pub id: CustomId,
    /// What a client shows on its button, such as `Merge when the pipeline
    /// succeeds`.
    pub label: Label,
    /// What it does, for people, such as a client's tooltip.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<Note>,
    /// Whether it acts only at the head commit the person saw, as `merge`
    /// does: rho reads the summary again, refuses if `head_oid` has changed,
    /// and sends `head_oid` to `act`. Absent: `false`.
    #[serde(default, deserialize_with = "null_as_default")]
    #[schemars(with = "Option<bool>")]
    pub pinned: bool,
    /// Whether it can't be undone or skips a safeguard, so a client asks
    /// before doing it. Absent: `false`.
    #[serde(default, deserialize_with = "null_as_default")]
    #[schemars(with = "Option<bool>")]
    pub destructive: bool,
    /// The states of the pull requests rho offers it for. Absent: `open`
    /// and `draft`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub states: Option<Vec<PullRequestState>>,
    /// The group of `groups` it shows in, or `merge`, the merge control.
    /// Absent, or a group `groups` doesn't list: on its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<CustomId>,
    /// Where it goes among the others in its place, lowest first; those
    /// with the same `order` keep the order `custom_actions` gives. In
    /// `merge`, rho's own methods are at 0, so one below 0 comes before
    /// them. Absent: 0.
    #[serde(default, deserialize_with = "null_as_default")]
    #[schemars(with = "Option<i32>")]
    pub order: i32,
}

/// A menu of actions, in `describe`'s `groups`, such as a client's split
/// button.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct CustomGroup {
    pub id: CustomId,
    /// What a client shows on the menu's button.
    pub label: Label,
    /// Where it goes among the other groups and the actions on their own,
    /// lowest first. Absent: 0.
    #[serde(default, deserialize_with = "null_as_default")]
    #[schemars(with = "Option<i32>")]
    pub order: i32,
}

/// Whether a pull request lets the account do an action now, in `detail`'s
/// `custom_actions`. An action `detail` leaves out is available.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct CustomAvailability {
    /// An action `describe` offers. rho ignores one it doesn't.
    pub id: CustomId,
    pub available: bool,
    /// Why it isn't available, for people, such as `Only maintainers can
    /// merge without approvals.`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<Note>,
}

/// A step the forge will take on its own, such as a merge once the
/// pipeline passes, in `detail`'s `scheduled`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct Scheduled {
    /// What it will do, for people, such as `Merges when the pipeline
    /// succeeds`.
    pub label: Label,
    /// When it was set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<Timestamp>,
    /// The login that set it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    /// The action of `describe` that cancels it. rho ignores one it doesn't
    /// offer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cancel: Option<CustomId>,
}

/// The name of a custom action or group: 1 to 64 lowercase ASCII letters,
/// digits, `_`, `-` and `.`, starting with a letter.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(try_from = "String", into = "String")]
#[schemars(with = "String", extend("pattern" = "^[a-z][a-z0-9_.-]{0,63}$"))]
pub struct CustomId(String);

impl CustomId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Text that is no [`CustomId`].
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0:?} is not an id of 1 to 64 lowercase letters, digits, `_`, `-` and `.`, starting with a letter")]
pub struct InvalidCustomId(String);

impl TryFrom<String> for CustomId {
    type Error = InvalidCustomId;

    fn try_from(text: String) -> Result<Self, InvalidCustomId> {
        let mut bytes = text.bytes();
        let first = bytes.next().is_some_and(|byte| byte.is_ascii_lowercase());
        let rest = bytes.all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'_' | b'-' | b'.')
        });
        if first && rest && text.len() <= 64 {
            Ok(Self(text))
        } else {
            Err(InvalidCustomId(text))
        }
    }
}

impl From<CustomId> for String {
    fn from(id: CustomId) -> Self {
        id.0
    }
}

/// Plain text of at most `$max` characters, with no control characters: a
/// client shows it as it is, never as Markdown, HTML or a link.
macro_rules! plain_text {
    ($(#[$doc:meta])* $name:ident, $min:literal, $max:literal, $pattern:literal) => {
        #[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
        #[serde(try_from = "String", into = "String")]
        $(#[$doc])*
        #[schemars(with = "String", extend("pattern" = $pattern))]
        pub struct $name(String);

        impl $name {
            /// The most characters it holds.
            pub const MAX_CHARS: usize = $max;

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl TryFrom<String> for $name {
            type Error = InvalidText;

            fn try_from(text: String) -> Result<Self, InvalidText> {
                let chars = text.chars().count();
                if text.contains(char::is_control) {
                    Err(InvalidText::Control)
                } else if !($min..=$max).contains(&chars) {
                    Err(InvalidText::Length { min: $min, max: $max, chars })
                } else {
                    Ok(Self(text))
                }
            }
        }

        impl From<$name> for String {
            fn from(text: $name) -> Self {
                text.0
            }
        }
    };
}

pub(crate) use plain_text;

plain_text!(
    /// A button's or a step's text: 1 to 80 characters of plain text, with
    /// no control characters, newlines included.
    Label,
    1,
    80,
    "^[^\\u0000-\\u001f\\u007f-\\u009f]{1,80}$"
);

plain_text!(
    /// A description or a reason: up to 500 characters of plain text, with
    /// no control characters, newlines included.
    Note,
    0,
    500,
    "^[^\\u0000-\\u001f\\u007f-\\u009f]{0,500}$"
);

/// Text that is no [`Label`] or [`Note`].
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum InvalidText {
    #[error("it has a control character, such as a newline; it is plain text on one line")]
    Control,
    #[error("it has {chars} characters, and may have {min} to {max}")]
    #[non_exhaustive]
    Length {
        min: usize,
        max: usize,
        chars: usize,
    },
}
