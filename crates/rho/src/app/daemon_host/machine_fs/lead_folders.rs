//! The folders session control makes for the leads a session starts: made
//! and recorded as `rho/fs/make_folder` does, without the host call, which
//! the daemon refuses an agent's connection.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use rho_protocol::RpcError;

use super::{check_name, folders, host_path, made::LEADS, MadeFolders};
use crate::app::session_control::{serve_lead_folders, LeadFolders};

/// Hands session control the leads' folders of the daemon whose home is
/// `rho_home`, which records those it makes in `made`.
pub(in crate::app::daemon_host) fn serve(rho_home: &Path, made: &Arc<MadeFolders>) {
    serve_lead_folders(Folders {
        rho_home: rho_home.to_path_buf(),
        made: Arc::clone(made),
    });
}

struct Folders {
    rho_home: PathBuf,
    made: Arc<MadeFolders>,
}

impl LeadFolders for Folders {
    fn root(&self) -> PathBuf {
        let leads = self.rho_home.join(LEADS);
        // While it is not made, only the home's symlinks can be resolved.
        leads
            .canonicalize()
            .or_else(|_| self.rho_home.canonicalize().map(|home| home.join(LEADS)))
            .unwrap_or(leads)
    }

    fn first_free(&self, name: &str) -> PathBuf {
        folders::first_free(&self.root(), name)
    }

    fn make(&self, name: &str) -> Result<PathBuf, RpcError> {
        check_name(name)?;
        let made = folders::make_folder(&self.rho_home.join(LEADS), Some(name), &self.made)?;
        Ok(PathBuf::from(made.as_str()))
    }

    fn remove_empty(&self, folder: &Path) -> Result<(), RpcError> {
        folders::remove_empty_folder(&host_path(folder)?, &self.made)
    }
}
