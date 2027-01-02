//! Where a person put a row among the others of its list: a session among the
//! sessions, or a bot among the bots, which may be on several machines.
//! [`SESSION_PLACE`] puts a session at one, and [`super::BotSetParams::place`]
//! a bot.

use std::cmp::Ordering;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::SessionId;

/// Put a saved session at a [`Place`], whatever its mark, which stays as it
/// is. Only this and [`super::SessionMarkParams::place`] change a session's
/// place: no other mark does, nor a turn or a restart. Requires
/// [`super::DaemonFeature::SessionPlace`]; an earlier daemon answers
/// [`crate::ErrorCode::MethodNotFound`].
pub const SESSION_PLACE: &str = "rho/session/place";

/// Params of [`SESSION_PLACE`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionPlaceParams {
    pub session: SessionId,
    pub place: Place,
}

impl SessionPlaceParams {
    /// Builds it from each of its fields.
    pub fn new(session: SessionId, place: Place) -> Self {
        Self { session, place }
    }
}

/// Result of [`SESSION_PLACE`]: the place is saved, on a session the daemon
/// has not loaded too, and [`super::SESSION_LIST_DETAILED`] has it. If it
/// changed, clients attached to the session receive
/// [`super::SessionEvent::MarkChanged`] with the mark as it was, and list the
/// sessions again. A session nothing is saved under is
/// [`crate::ErrorCode::SessionNotFound`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionPlaceResponse {}

/// How many digits a [`Place`]'s whole seconds take: enough until 2286.
const SECONDS_DIGITS: usize = 10;

/// The last second [`SECONDS_DIGITS`] can write.
const LAST_SECOND: u64 = 9_999_999_999;

/// The most digits a [`Place`] may have.
//
// Measured with `Place::between`: when each row is dropped right next to the
// last, always in the gap that leaves the least room, this takes more than
// 2,000 drops. A page of 1,000 sessions whose places are all this long is
// about 1.5 MB, of the 16 MiB that `crate::MAX_LINE_BYTES` allows.
pub const PLACE_MAX_DIGITS: usize = 1024;

/// A row's place in an order the person makes. Moving a row writes its own
/// place and no other's: there is always room between two.
///
/// It is a time in Unix seconds, written in digits: ten for the whole
/// seconds, then any number for a fraction, with no point between and no 0
/// at the end of the fraction. So places compare as text, also across
/// machines: `1792133980` < `17921339805` < `1792133981`. The ten digits
/// always stand, as a shortened `179213398` would leave no room before
/// `1792133980`, and neither would a fraction `50` after `5`, or anything
/// before zeros alone.
///
/// The time only makes a place fit among rows nobody moved, which have one
/// of when they came ([`Self::since`]).
#[derive(
    Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(try_from = "String", into = "String")]
#[schemars(with = "String")]
pub struct Place(String);

impl Place {
    /// The place of the row `id`, a UUID, that came at `at`, in Unix seconds:
    /// a pinned session's since it was pinned, or a bot's since it was
    /// added. 0 for a bot whose daemon kept no time. Rows of the same second
    /// are in the order of their ids.
    pub fn since(at: u64, id: &str) -> Self {
        Self::written(at, String::new(), id)
    }

    /// A place for the row `id` after `after` and before `before`, either
    /// absent at an end of the list: then a second past the last one there.
    /// `None` when `after` isn't before `before`, and with neither, which
    /// leaves no row to go by.
    ///
    /// Two devices that drop different rows into one gap get different
    /// places, as each ends in digits of its row's id. These don't add up:
    /// the next place between takes only as many of them as it needs. Only
    /// after some two thousand drops into one gap would one be longer than
    /// [`PLACE_MAX_DIGITS`], which a daemon refuses.
    pub fn between(after: Option<&Self>, before: Option<&Self>, id: &str) -> Option<Self> {
        let (low, high) = match (after, before) {
            (Some(after), Some(before)) if after >= before => return None,
            (after, before) => (after.map(Self::parts), before.map(Self::parts)),
        };
        let (seconds, low, high) = match (low, high) {
            (None, None) => return None,
            (Some((LAST_SECOND, low)), None) => (LAST_SECOND, low, None),
            (Some((seconds, _)), None) => return Some(Self::since(seconds + 1, id)),
            (None, Some((0, high))) => (0, "", Some(high)),
            (None, Some((seconds, _))) => return Some(Self::since(seconds - 1, id)),
            (Some((after, low)), Some((before, high))) => match before - after {
                0 => (after, low, Some(high)),
                1 => (after, low, None),
                apart => return Some(Self::since(after + apart / 2, id)),
            },
        };
        Some(Self::written(seconds, fraction_between(low, high), id))
    }

    /// Its digits.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// `fraction` after `seconds`, then the digits of `id`.
    fn written(seconds: u64, fraction: String, id: &str) -> Self {
        let own = id.chars().filter_map(|c| c.to_digit(16)).take(6);
        let own = own.fold(0, |own, digit| own * 16 + digit);
        let seconds = seconds.min(LAST_SECOND);
        // The 1 keeps a 0 off the end.
        Self(format!("{seconds:010}{fraction}{own:08}1"))
    }

    /// Its whole seconds and its fraction.
    fn parts(&self) -> (u64, &str) {
        let (seconds, fraction) = self.0.split_at(SECONDS_DIGITS);
        // Checked when it was made: ten digits always fit.
        (seconds.parse().unwrap_or(LAST_SECOND), fraction)
    }
}

/// The shortest fraction found between `low` and `high`, 1 when absent, that
/// neither begins, so that it stays between them whatever follows it.
fn fraction_between(low: &str, high: Option<&str>) -> String {
    let mut low = low.bytes().map(|digit| digit - b'0');
    let mut high = high.map(|high| high.bytes().map(|digit| digit - b'0'));
    let mut found = String::new();
    loop {
        let from = low.next().unwrap_or(0);
        let to = high.as_mut().map_or(10, |high| high.next().unwrap_or(0));
        let digit = match to.cmp(&from) {
            Ordering::Greater if to - from > 1 => from + (to - from) / 2,
            _ => from,
        };
        found.push(char::from(b'0' + digit));
        if digit != from {
            return found;
        }
        if to > from {
            // Whatever follows is before `high` now.
            high = None;
        }
    }
}

/// Why digits are no [`Place`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum PlaceError {
    #[error("a place has at most {PLACE_MAX_DIGITS} digits, not {0}")]
    TooLong(usize),
    #[error("a place is ten digits of seconds, then a fraction that doesn't end in 0, and not only zeros")]
    Malformed,
}

impl TryFrom<String> for Place {
    type Error = PlaceError;

    fn try_from(digits: String) -> Result<Self, PlaceError> {
        if digits.len() > PLACE_MAX_DIGITS {
            return Err(PlaceError::TooLong(digits.len()));
        }
        let ends_in_zero = digits.len() > SECONDS_DIGITS && digits.ends_with('0');
        let is_number = digits.bytes().all(|digit| digit.is_ascii_digit());
        let is_zero = digits.bytes().all(|digit| digit == b'0');
        if digits.len() < SECONDS_DIGITS || ends_in_zero || is_zero || !is_number {
            return Err(PlaceError::Malformed);
        }
        Ok(Self(digits))
    }
}

impl From<Place> for String {
    fn from(place: Place) -> Self {
        place.0
    }
}

#[cfg(test)]
#[path = "place_tests.rs"]
mod tests;
