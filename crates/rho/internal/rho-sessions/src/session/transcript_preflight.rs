//! Size the high-fanout rows before serde materializes an internally tagged
//! session entry. The storage decoder remains the authority on row contents.
use serde::{
    de::{IgnoredAny, SeqAccess, Visitor},
    Deserialize, Deserializer,
};

use super::{check, SnapshotError, TranscriptBudget, TranscriptFailure, ENTRIES};

pub(super) fn check_rows(bytes: &[u8], cancelled: &impl Fn() -> bool) -> Result<(), SnapshotError> {
    let mut total = 0;
    for entry in serde_json::Deserializer::from_slice(bytes).into_iter::<Shape>() {
        if cancelled() {
            return Err(TranscriptFailure::Interrupted.into());
        }
        total += entry
            .map_err(|_| TranscriptFailure::Unavailable)?
            .display_messages;
        check(TranscriptBudget::Entries, total, ENTRIES)?;
    }
    Ok(())
}

#[derive(Deserialize)]
struct Shape {
    #[serde(default, deserialize_with = "count_rows")]
    display_messages: u64,
}

fn count_rows<'de, D: Deserializer<'de>>(decoder: D) -> Result<u64, D::Error> {
    struct Count;
    impl<'de> Visitor<'de> for Count {
        type Value = u64;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("display rows")
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut rows: A) -> Result<u64, A::Error> {
            let mut count = 0;
            while rows.next_element::<IgnoredAny>()?.is_some() {
                count += 1;
            }
            Ok(count)
        }
    }
    decoder.deserialize_seq(Count)
}
