//! Short names for an id, an age, and a count.

/// The start of an id, enough to tell it from others: of a session, a job or
/// a workflow run.
pub(crate) fn short_id(id: &str) -> String {
    id.chars().take(8).collect()
}

/// How long before `now` something changed, such as `2h ago`.
pub(crate) fn format_updated_ago(updated_at: u64, now: u64) -> String {
    let age_secs = now.saturating_sub(updated_at);
    if age_secs < 60 {
        return format!("{age_secs}s ago");
    }
    let minutes = age_secs / 60;
    if minutes < 60 {
        return format!("{minutes}m ago");
    }
    let hours = minutes / 60;
    if hours < 48 {
        return format!("{hours}h ago");
    }
    let days = hours / 24;
    format!("{days}d ago")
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
