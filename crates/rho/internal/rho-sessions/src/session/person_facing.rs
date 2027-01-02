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
    let rho_home = rho_other_agents::paths::home_of(session_root).unwrap_or(session_root);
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
        let Some((root, _)) = rho_bot::paths::bot_address(&session.cwd, rho_home) else {
            return true;
        };
        session.mark = Some(SessionMark::Done {
            at: session.updated_at,
        });
        !bots
            .entry(root)
            .or_insert_with(|| rho_bot::bot_sessions(rho_home, root))
            .contains(&session.id)
    });
}
