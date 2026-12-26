//! One clock per bot, one cursor per linked conversation. Only an actual
//! owner request ticks the clock, never a notification by itself.

use std::collections::{BTreeMap, VecDeque};

#[derive(Default)]
pub(super) struct Activity(u64);

#[derive(Default)]
pub(super) struct Cursor<S> {
    sent: BTreeMap<S, VecDeque<Mark>>,
    seen: u64,
}

struct Mark {
    version: u64,
    cutoff_ms: i64,
}

impl<S: Ord> Cursor<S> {
    pub(super) fn forget_source(&mut self, scope: S) {
        self.sent.remove(&scope);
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
            sent: BTreeMap::new(),
        }
    }

    pub(super) fn owner_request<'a, K: Eq, S: Ord + 'a>(
        &mut self,
        linked: impl Iterator<Item = (K, &'a mut Cursor<S>)>,
        here: K,
        request: Request<S>,
    ) -> bool {
        let mut destination = None;
        let mut latest = 0;
        for (place, cursor) in linked {
            // A queued question can fall between two visits to the same source.
            // Keep one older mark per independently revocable scope, plus the
            // boundaries that a still eligible question could distinguish.
            for marks in cursor.sent.values_mut() {
                while marks
                    .get(1)
                    .is_some_and(|mark| mark.cutoff_ms < request.oldest_eligible_ms)
                {
                    marks.pop_front();
                }
                if place == here {
                    continue;
                }
                if let Some(mark) = marks
                    .iter()
                    .rev()
                    .find(|mark| request.asked_ms.is_none_or(|asked| asked > mark.cutoff_ms))
                {
                    latest = latest.max(mark.version);
                }
            }
            if place == here {
                destination = Some(cursor);
            }
        }
        let Some(cursor) = destination else {
            return false;
        };
        let notify = latest > cursor.seen;
        cursor.seen = cursor.seen.max(latest);

        let marks = cursor.sent.entry(request.scope).or_default();
        if marks
            .back()
            .is_some_and(|mark| mark.cutoff_ms == request.cutoff_ms)
        {
            marks.pop_back();
        }
        self.0 += 1;
        marks.push_back(Mark {
            version: self.0,
            cutoff_ms: request.cutoff_ms,
        });
        notify
    }
}

#[cfg(test)]
#[path = "activity_tests.rs"]
mod tests;
