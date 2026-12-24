use std::time::{SystemTime, UNIX_EPOCH};

use super::{PickerItem, UiPicker};
use crate::session::SessionSummary;

pub(super) fn session_picker(
    sessions: Vec<SessionSummary>,
    current_session_id: Option<&str>,
) -> UiPicker {
    let now = now_unix_secs();
    UiPicker::resume_session(
        "Resume session",
        sessions
            .into_iter()
            .filter(|session| {
                session.has_messages() && current_session_id != Some(session.id.as_str())
            })
            .map(|session| session_item(session, now))
            .collect(),
    )
    .with_key_hints(super::PickerKeyHints {
        tab: super::TabKey::CompleteFilter,
        row_delete: true,
        ..Default::default()
    })
    .with_confirm_verb("resume")
    .with_restore_status("select session")
}

/// A session's row: its name ([`crate::title::session_name`]), and its
/// messages as plain text on one line ([`crate::title::placeholder`]).
fn session_item(session: SessionSummary, now: u64) -> PickerItem {
    let short_id = short_session_id(&session.id);
    let first_user_preview = session
        .first_user_message
        .as_deref()
        .and_then(crate::title::placeholder);
    let title = crate::title::session_name(&session)
        .as_deref()
        .map(preview_text)
        .unwrap_or_else(|| format!("session {short_id}"));
    let preview = session
        .title
        .as_ref()
        .and(first_user_preview)
        .filter(|preview| preview != &title);
    let last_user = session
        .last_user_message
        .as_deref()
        .and_then(crate::title::placeholder);
    let updated = format_updated_ago(session.updated_at, now);
    let detail = match last_user {
        Some(last_user) if last_user != title => {
            format!("updated {updated} · last: {last_user} · id {short_id}")
        }
        Some(_) | None => format!("updated {updated} · id {short_id}"),
    };
    PickerItem {
        detail: Some(detail.into()),
        preview,
        search_terms: session_search_terms(&session),
        ..PickerItem::new(title, session.id)
    }
}

/// `session`'s id, to paste, and its first and last messages as plain text
/// across their lines, each cut to a label's 80 characters as the row was
/// before it showed their first line alone, so a filter still finds what it
/// found then.
pub(super) fn session_search_terms(session: &SessionSummary) -> Vec<String> {
    [&session.first_user_message, &session.last_user_message]
        .into_iter()
        .filter_map(|message| message.as_deref().and_then(crate::title::label))
        .chain([session.id.clone()])
        .collect()
}

pub(super) fn short_session_id(id: &str) -> String {
    id.chars().take(8).collect()
}

/// A session's name, `text`, on one line, cut to fit a row.
pub(super) fn preview_text(text: &str) -> String {
    let text = text.replace('\n', " ");
    if text.chars().count() <= 80 {
        return text;
    }
    let mut preview = text.chars().take(79).collect::<String>();
    preview.push('…');
    preview
}

pub(super) fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or_default()
}

/// Relative age for resume-picker recency, e.g. `2h ago`.
pub(super) fn format_updated_ago(updated_at: u64, now: u64) -> String {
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

#[cfg(test)]
#[path = "session_picker_tests.rs"]
mod tests;
