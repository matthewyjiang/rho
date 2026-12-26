//! One clock per bot, one cursor per linked conversation. Only an actual
//! owner request ticks the clock, never a notification by itself.

use std::collections::VecDeque;

#[derive(Default)]
pub(super) struct Activity(u64);

#[derive(Default)]
pub(super) struct Cursor<S> {
    sent: VecDeque<Mark<S>>,
    seen: u64,
}

struct Mark<S> {
    version: u64,
    cutoff_ms: i64,
    scope: S,
}

impl<S: Eq> Cursor<S> {
    pub(super) fn forget_source(&mut self, scope: S) {
        self.sent.retain(|mark| mark.scope != scope);
    }
}

pub(super) struct Request<S> {
    pub(super) scope: S,
    pub(super) asked_ms: Option<i64>,
    pub(super) cutoff_ms: i64,
    pub(super) oldest_eligible_ms: i64,
}

impl Activity {
    pub(super) fn join<S>(&self) -> Cursor<S> {
        Cursor {
            seen: self.0,
            sent: VecDeque::new(),
        }
    }

    pub(super) fn owner_request<'a, K: Eq, S: 'a>(
        &mut self,
        linked: impl Iterator<Item = (K, &'a mut Cursor<S>)>,
        here: K,
        request: Request<S>,
    ) -> bool {
        let mut destination = None;
        let mut latest = 0;
        for (place, cursor) in linked {
            if place == here {
                destination = Some(cursor);
            } else if let Some(mark) = cursor
                .sent
                .iter()
                .rev()
                .find(|mark| request.asked_ms.is_none_or(|asked| asked > mark.cutoff_ms))
            {
                latest = latest.max(mark.version);
            }
        }
        let Some(cursor) = destination else {
            return false;
        };
        let notify = latest > cursor.seen;
        cursor.seen = cursor.seen.max(latest);

        // A queued question can fall between two visits to this same source.
        // Keep just the last mark before the oldest possible question, and
        // coalesce visits that no question can distinguish.
        while cursor
            .sent
            .get(1)
            .is_some_and(|mark| mark.cutoff_ms < request.oldest_eligible_ms)
        {
            cursor.sent.pop_front();
        }
        if cursor
            .sent
            .back()
            .is_some_and(|mark| mark.cutoff_ms == request.cutoff_ms)
        {
            cursor.sent.pop_back();
        }
        self.0 += 1;
        cursor.sent.push_back(Mark {
            version: self.0,
            cutoff_ms: request.cutoff_ms,
            scope: request.scope,
        });
        notify
    }
}

#[cfg(test)]
#[path = "activity_tests.rs"]
mod tests;
