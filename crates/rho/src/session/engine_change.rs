//! A session whose engine changes mid-conversation: a handoff
//! (`StoredCompactionFacts::handoff`) moves its turns to another model or
//! runtime, in place, under the same id. The header's engine
//! ([`super::SessionEngine`]) is what the session was created on.
//!
//! - **Runtime** follows the branch: the latest handoff on the active
//!   branch names the runtime that runs the session's turns now
//!   ([`Session::handed_off_runtime`]), else the header's engine does.
//! - **Model** follows the session, as for any model switch: its saved
//!   settings, which every save records on the newest node whichever
//!   branch is active, name it. A handoff's own node records the settings
//!   the session switches to, so a reopen right after it lands on the
//!   model it moved to; a later switch with nothing to hand off writes no
//!   handoff, only settings.
//!
//! A handoff that moves the turns to another runtime raises the file's
//! header to [`ENGINE_CHANGE_VERSION`] before its node is saved: a release
//! that predates it would reopen the session on the runtime the header
//! names, so it refuses the file instead. Only such files take that
//! version, so every other session still opens in an older release, one
//! whose handoffs kept the runtime as a plain compaction.

use rho_protocol::AgentRuntime;

use super::{
    append_cursor::AppendCursor,
    persistence::{SessionEntry, ENGINE_CHANGE_VERSION},
    tree::{SessionTree, StoredCompactionFacts},
    Session,
};

impl Session {
    /// The runtime the latest handoff on the session's active branch moved
    /// its turns to; `None` when no handoff there did, so they run on what
    /// the session was created on.
    pub(crate) fn handed_off_runtime(&self) -> anyhow::Result<Option<AgentRuntime>> {
        self.with_session_tree(|tree| Ok(tree.latest_handoff()?.map(|handoff| handoff.to.runtime)))
    }

    /// Readies the header of the file `cursor` appends to, whose parsed
    /// `tree` it holds, for a node whose compaction records `facts`: one
    /// that moves the session's turns to another runtime first raises it
    /// to [`ENGINE_CHANGE_VERSION`], once. The header goes first, so a
    /// crash before the node leaves a file older releases refuse without
    /// need, never one they misread.
    pub(super) fn prepare_header_for(
        &self,
        facts: Option<&StoredCompactionFacts>,
        cursor: &mut AppendCursor,
        tree: &mut SessionTree,
    ) -> anyhow::Result<()> {
        let changes_runtime = facts
            .and_then(|facts| facts.handoff.as_ref())
            .is_some_and(|handoff| handoff.from.runtime != handoff.to.runtime);
        if !changes_runtime || tree.effective_format_version() >= ENGINE_CHANGE_VERSION {
            return Ok(());
        }
        let (mut header, rest) = self.read_for_rewrite()?;
        let SessionEntry::Session { version, .. } = &mut header else {
            anyhow::bail!("session file does not start with session metadata");
        };
        *version = ENGINE_CHANGE_VERSION;
        self.replace_file(cursor, &header, &rest)?;
        tree.set_version(ENGINE_CHANGE_VERSION);
        Ok(())
    }
}

#[cfg(test)]
#[path = "engine_change_tests.rs"]
mod tests;
