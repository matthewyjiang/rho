//! The folders session control makes for the leads a session starts: made
//! and recorded as `rho/fs/make_folder` does, without the host call, which
//! the daemon refuses an agent's connection.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use rho_protocol::RpcError;

use super::{folders, host_path, MadeFolders};
use crate::app::session_control::{FolderMaker, LeadFolders};

/// Hands session control the daemon's `rho_home`, whose leads' folders it
/// makes and records in `made`.
pub(in crate::app::daemon_host) fn serve(rho_home: &Path, made: &Arc<MadeFolders>) {
    LeadFolders::new(rho_home, Maker(Arc::clone(made))).serve();
}

struct Maker(Arc<MadeFolders>);

impl FolderMaker for Maker {
    fn make(&self, parent: &Path, name: &str) -> Result<PathBuf, RpcError> {
        let made = folders::make_folder(parent, Some(name), &self.0)?;
        Ok(PathBuf::from(made.as_str()))
    }

    fn remove_empty(&self, folder: &Path) -> Result<(), RpcError> {
        folders::remove_empty_folder(&host_path(folder)?, &self.0)
    }
}
