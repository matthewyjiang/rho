//! A session whose engine changes mid-conversation: a handoff
//! (`StoredCompactionFacts::handoff`) moves its turns to another model or
//! runtime, in place, under the same id. The header's engine
//! ([`super::SessionEngine`]) is what the session was created on; the
//! latest handoff on its active branch says what runs its turns now. A
//! handoff that keeps the runtime changes only the model, which the
//! session's saved settings carry, as for any model switch.
//!
//! A handoff that moves the turns to another runtime raises the file's
//! header to [`ENGINE_CHANGE_VERSION`] before its node is saved: a release
//! that predates it would reopen the session on the runtime the header
//! names, so it refuses the file instead. Only such files take that
//! version, so every other session still opens in an older release.

use std::{fs, io::Write};

use rho_protocol::HandoffSide;

use super::{
    append_cursor::AppendCursor,
    layout::set_private_file_permissions,
    persistence::{SessionEntry, ENGINE_CHANGE_VERSION},
    tree::SessionTree,
    Session,
};
use crate::agent::AgentRuntime;

impl Session {
    /// The runtime and model the latest handoff on the session's active
    /// branch moved its turns to; `None` when no handoff there did, so
    /// they run on what the session was created on.
    pub(crate) fn handed_off_to(&self) -> anyhow::Result<Option<HandoffSide>> {
        self.with_session_tree(|tree| Ok(tree.latest_handoff()?.map(|handoff| handoff.to.clone())))
    }

    /// Refuses to run the session's turns on `runtime`, the one its agent
    /// binds, when a handoff moved them to another: a reopen runs them on
    /// what the handoff moved them to, never back on what the header names.
    pub(crate) fn require_runtime(&self, runtime: AgentRuntime) -> anyhow::Result<()> {
        let Some(to) = self.handed_off_to()? else {
            return Ok(());
        };
        match AgentRuntime::try_from(to.runtime) {
            Ok(to) if to == runtime => Ok(()),
            Ok(to) => anyhow::bail!(
                "session {} was handed off to {}, which this rho does not reopen it on",
                self.id,
                to.display_name()
            ),
            Err(_) => anyhow::bail!(
                "session {} was handed off to a runtime this rho does not know",
                self.id
            ),
        }
    }

    /// Raises the header of the file `cursor` appends to, whose parsed
    /// `tree` it holds, to [`ENGINE_CHANGE_VERSION`], before a node that
    /// moves the session's turns to another runtime is appended. Rewrites
    /// the whole file once, atomically, keeping every record after the
    /// header as it is; a file already raised is left alone. The header
    /// goes first, so a crash before the node leaves only a file older
    /// releases refuse without need.
    pub(super) fn raise_to_engine_change_version(
        &self,
        cursor: &mut AppendCursor,
        tree: &mut SessionTree,
    ) -> anyhow::Result<()> {
        if tree.effective_format_version() >= ENGINE_CHANGE_VERSION {
            return Ok(());
        }
        let contents = fs::read(&self.path)?;
        let header_end = contents
            .iter()
            .position(|byte| *byte == b'\n')
            .ok_or_else(|| anyhow::anyhow!("session file has no complete header"))?;
        let mut header: SessionEntry = serde_json::from_slice(&contents[..header_end])?;
        let SessionEntry::Session { version, .. } = &mut header else {
            anyhow::bail!("session file does not start with session metadata");
        };
        *version = ENGINE_CHANGE_VERSION;
        let parent = self
            .path
            .parent()
            .ok_or_else(|| anyhow::anyhow!("session file has no parent directory"))?;
        let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
        set_private_file_permissions(temporary.as_file())?;
        serde_json::to_writer(&mut temporary, &header)?;
        temporary.write_all(&contents[header_end..])?;
        temporary.as_file().sync_all()?;
        temporary.persist(&self.path)?;
        // The next append finds the file's end again.
        cursor.valid_len = None;
        tree.set_version(ENGINE_CHANGE_VERSION);
        Ok(())
    }
}

#[cfg(test)]
#[path = "engine_change_tests.rs"]
mod tests;
