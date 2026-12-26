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

impl Cursor {
    pub(super) fn forget_source(&mut self) {
        self.latest = 0;
        self.at_ms = 0;
    }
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
        for (place, cursor) in linked {
            if place == here {
                destination = Some(cursor);
            } else if asked_ms.is_none_or(|asked| asked > cursor.at_ms) {
                latest = latest.max(cursor.latest);
            }
        }
        let Some(cursor) = destination else {
            return false;
        };
        let notify = latest > cursor.seen;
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
