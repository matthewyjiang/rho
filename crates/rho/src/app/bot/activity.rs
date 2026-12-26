//! One clock per bot, one cursor per linked conversation. Reading a cue
//! never ticks the clock. Only an actual owner request does.

#[derive(Default)]
pub(super) struct Activity(u64);

#[derive(Default)]
pub(super) struct Cursor {
    latest: u64,
    seen: u64,
    at_ms: i64,
}

impl Activity {
    pub(super) fn join(&self) -> Cursor {
        Cursor {
            seen: self.0,
            ..Cursor::default()
        }
    }

    /// Coalesce activity elsewhere. A queued turn older than the latest
    /// activity leaves it for the next turn rather than spending it early.
    pub(super) fn owner_request<'a, K: Eq>(
        &mut self,
        linked: impl Iterator<Item = (K, &'a mut Cursor)>,
        here: K,
        asked_ms: Option<i64>,
        cutoff_ms: i64,
    ) -> bool {
        let mut destination = None;
        let mut latest = 0;
        let mut after = 0;
        for (place, cursor) in linked {
            if place == here {
                destination = Some(cursor);
            } else {
                latest = latest.max(cursor.latest);
                after = after.max(cursor.at_ms);
            }
        }
        let Some(cursor) = destination else {
            return false;
        };
        let notify = latest > cursor.seen && asked_ms.is_none_or(|asked| asked > after);
        if notify {
            cursor.seen = latest;
        }
        self.0 += 1;
        cursor.latest = self.0;
        cursor.at_ms = cutoff_ms;
        notify
    }
}

#[cfg(test)]
#[path = "activity_tests.rs"]
mod tests;
