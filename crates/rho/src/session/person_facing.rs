//! Which saved sessions a person picks from, as every list of them shows.

use std::{cell::OnceCell, path::Path};

use super::{index, persistence::SessionStore, SessionMark, SessionOrigin, SessionSummary};

/// Those saved in workspace `cwd`, newest first.
pub(super) fn list(
    session_root: &Path,
    cwd: &Path,
    when_busy: index::WhenBusy,
    messages: index::Messages,
) -> anyhow::Result<Vec<SessionSummary>> {
    let mut sessions = SessionStore::new(session_root, cwd).list(when_busy, messages)?;
    keep(session_root, &mut sessions);
    Ok(sessions)
}

/// Those saved in any workspace, newest first.
pub(super) fn list_all(
    session_root: &Path,
    when_busy: index::WhenBusy,
    messages: index::Messages,
    check: index::FileCheck,
) -> anyhow::Result<Vec<SessionSummary>> {
    let mut sessions = index::list_all_when(session_root, when_busy, messages, check)?;
    keep(session_root, &mut sessions);
    Ok(sessions)
}

/// Leaves in `sessions`, saved under `session_root`, those of person-facing
/// origins (see [`SessionOrigin::is_person_facing`]) and those older than
/// origins.
///
/// A session of the machine's bot, its private chat or one that answers in a
/// channel, is found with the bot, so it is listed only while pinned. One
/// that no longer is, as its place went to another or the channel or the bot
/// is gone, is listed as done, so that a person finds it to read or delete. The bot's record tells them
/// apart at each listing, so no save can leave one out.
pub(super) fn keep(session_root: &Path, sessions: &mut Vec<SessionSummary>) {
    let rho_home = session_root.parent().unwrap_or(session_root);
    // Read after the list, so a session that just began is in it.
    let of_bot = OnceCell::new();
    sessions.retain_mut(|session| {
        if !session.origin.is_none_or(SessionOrigin::is_person_facing) {
            return false;
        }
        let is_pinned = matches!(session.mark, Some(SessionMark::Pinned { .. }));
        let is_bots = || crate::paths::bot_place(&session.cwd, rho_home).is_some();
        if is_pinned || !is_bots() {
            return true;
        }
        session.mark = Some(SessionMark::Done {
            at: session.updated_at,
        });
        let of_bot = of_bot.get_or_init(|| crate::app::bot::bot_sessions(rho_home));
        !of_bot.contains(&session.id)
    });
}
