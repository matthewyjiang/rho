//! Which saved sessions a person picks from, as every list of them shows.

use std::{collections::BTreeMap, path::Path};

use super::{SessionMark, SessionOrigin, SessionSummary};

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
    let mut bots = BTreeMap::new();
    sessions.retain_mut(|session| {
        if !session.origin.is_none_or(SessionOrigin::is_person_facing) {
            return false;
        }
        let is_pinned = matches!(session.mark, Some(SessionMark::Pinned { .. }));
        if is_pinned {
            return true;
        }
        let Some((root, _)) = crate::paths::bot_address(&session.cwd, rho_home) else {
            return true;
        };
        session.mark = Some(SessionMark::Done {
            at: session.updated_at,
        });
        bots.entry(root)
            .or_insert_with(|| crate::app::bot::bot_sessions(rho_home, root))
            .as_ref()
            .is_some_and(|ids| !ids.contains(&session.id))
    });
}
