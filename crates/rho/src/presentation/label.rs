//! Short names for an id, an age, and a count.

/// The start of an id, enough to tell it from others: of a session, a job or
/// a workflow run.
pub(crate) fn short_id(id: &str) -> String {
    id.chars().take(8).collect()
}

/// `1 session`, `3 sessions`.
pub(crate) fn plural(count: usize, noun: &str) -> String {
    if count == 1 {
        format!("1 {noun}")
    } else {
        format!("{count} {noun}s")
    }
}

#[cfg(test)]
#[path = "label_tests.rs"]
mod tests;
