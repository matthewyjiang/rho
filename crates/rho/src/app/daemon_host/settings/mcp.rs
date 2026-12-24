//! `rho/mcp/config/*`'s side of the settings store: `[mcp.servers]` read
//! without its secret values, and a locked edit of it that the sync module
//! drives, so it can journal what a write replaces between checking the
//! revision and saving (`crate::config::apply_mcp_changes`).
//!
//! The revision is keyed with a secret this daemon process draws once, so
//! it tells a client nothing about the secret values it covers; a restart
//! makes every earlier revision stale.

use std::sync::OnceLock;

use rho_protocol::{ConfigRevision, ErrorCode, McpConfigGetResponse, RpcError};
use tokio::sync::MutexGuard;

use super::{change_error, file, AgentFile, ConfigStore};
use crate::config::{
    mcp_server_entries, mcp_servers_revision, ChangeError, Config, ConfigDocument, ConfigWarning,
};

impl ConfigStore {
    /// `config.toml` as it is now, whether or not it loads.
    pub(in crate::app::daemon_host) fn agent_document(&self) -> Result<ConfigDocument, RpcError> {
        file::read_document(&self.agent_path)
    }

    /// Answers `rho/mcp/config/get`.
    pub(in crate::app::daemon_host) fn mcp_config(&self) -> Result<McpConfigGetResponse, RpcError> {
        let doc = self.agent_document()?;
        Ok(McpConfigGetResponse::new(
            mcp_revision(&doc),
            mcp_server_entries(&doc),
        ))
    }

    /// Opens `config.toml` to edit its MCP servers while they are still at
    /// `revision`, refusing with `ConfigConflict` otherwise. The file stays
    /// locked against every other writer until the edit is dropped, which
    /// saving it does not do.
    pub(in crate::app::daemon_host) async fn edit_mcp_at(
        &self,
        revision: &ConfigRevision,
    ) -> Result<McpEdit<'_>, RpcError> {
        // Locked before the revision check, so the servers the client read
        // are the ones changed.
        let edit = self.edit_mcp().await?;
        refuse_stale(edit.doc(), revision)?;
        Ok(edit)
    }

    /// `config.toml` as it is now, refused with `ConfigConflict` unless its
    /// MCP servers are still at `revision`.
    pub(in crate::app::daemon_host) fn mcp_document_at(
        &self,
        revision: &ConfigRevision,
    ) -> Result<ConfigDocument, RpcError> {
        let doc = self.agent_document()?;
        refuse_stale(&doc, revision)?;
        Ok(doc)
    }

    /// Opens `config.toml` to edit its MCP servers as they are now, as
    /// [`Self::edit_mcp_at`] does without the revision check.
    pub(in crate::app::daemon_host) async fn edit_mcp(&self) -> Result<McpEdit<'_>, RpcError> {
        let file = self.agent_to_edit().await?;
        let edit = file::Edit::open(&self.agent_path)?;
        Ok(McpEdit {
            store: self,
            file,
            edit,
        })
    }
}

/// An open edit of `config.toml`'s MCP servers ([`ConfigStore::edit_mcp`]).
pub(in crate::app::daemon_host) struct McpEdit<'a> {
    store: &'a ConfigStore,
    // Before `file`, since fields drop in order: the next writer to take the
    // mutex must find the file unlocked, not refuse it as being edited.
    edit: file::Edit,
    file: MutexGuard<'a, AgentFile>,
}

impl<'a> McpEdit<'a> {
    /// The file as it is now.
    pub(in crate::app::daemon_host) fn doc(&self) -> &ConfigDocument {
        &self.edit.doc
    }

    /// Applies `change`, which edits the document and returns what it now
    /// loads as, or leaves it as it was and says why not.
    pub(in crate::app::daemon_host) fn apply(
        mut self,
        change: impl FnOnce(&mut ConfigDocument) -> Result<(Config, Vec<ConfigWarning>), ChangeError>,
    ) -> Result<AppliedMcpEdit<'a>, RpcError> {
        change(&mut self.edit.doc).map_err(change_error)?;
        Ok(AppliedMcpEdit { open: self })
    }
}

/// An edit of the MCP servers with its change applied, ready to save.
pub(in crate::app::daemon_host) struct AppliedMcpEdit<'a> {
    open: McpEdit<'a>,
}

impl AppliedMcpEdit<'_> {
    /// The file with the change applied.
    pub(in crate::app::daemon_host) fn doc(&self) -> &ConfigDocument {
        self.open.doc()
    }

    /// Saves the change, publishing the config the file then loads as, and
    /// returns the revision of the servers it meant to leave, as
    /// [`ConfigStore::save_agent`] does for settings. The file stays locked
    /// against every other rho until this edit is dropped, so what the
    /// caller writes next lands beside the servers it saved.
    pub(in crate::app::daemon_host) fn save(&mut self) -> Result<ConfigRevision, RpcError> {
        let open = &mut self.open;
        let meant = mcp_revision(open.doc());
        open.store.save_agent(&mut open.file, &mut open.edit)?;
        Ok(meant)
    }

    /// Whether the file may hold the change, also after a failed
    /// [`Self::save`].
    pub(in crate::app::daemon_host) fn may_have_saved(&self) -> bool {
        self.open.edit.may_have_saved()
    }

    /// Takes back what [`Self::save`] saved, keeping what anyone else saved
    /// since, and publishes the config the file loads as. The file stays
    /// locked.
    pub(in crate::app::daemon_host) fn undo(&mut self) -> Result<(), RpcError> {
        let open = &mut self.open;
        open.edit.take_back()?;
        open.store.refresh_agent_blocking(&mut open.file.seen);
        Ok(())
    }
}

fn refuse_stale(doc: &ConfigDocument, revision: &ConfigRevision) -> Result<(), RpcError> {
    if *revision == mcp_revision(doc) {
        Ok(())
    } else {
        Err(RpcError::new(
            ErrorCode::ConfigConflict,
            "the MCP servers changed since that revision; read them again",
        ))
    }
}

/// The revision of the MCP servers `doc` holds, under this process's key.
fn mcp_revision(doc: &ConfigDocument) -> ConfigRevision {
    static KEY: OnceLock<[u8; 32]> = OnceLock::new();
    let key = KEY.get_or_init(|| {
        use rand::{rand_core::UnwrapErr, rngs::SysRng, Rng};
        let mut key = [0_u8; 32];
        UnwrapErr(SysRng).fill_bytes(&mut key);
        key
    });
    mcp_servers_revision(doc, key)
}
