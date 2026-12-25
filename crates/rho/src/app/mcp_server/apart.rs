//! Whether something beside the daemon serves MCP clients.

use std::path::{Path, PathBuf};

use super::{running_http, watch};
use crate::daemon;

/// Whether something beside the daemon, whose pid is `daemon`, serves MCP
/// over HTTP: a server that runs, or the service the docs have a person save.
/// Blocking.
pub(in crate::app) fn mcp_served_apart(home: &Path, daemon: Option<u32>) -> anyhow::Result<bool> {
    let running = running_http(&home.join(watch::DIR))?;
    if running
        .servers
        .iter()
        .any(|server| Some(server.pid) != daemon)
    {
        return Ok(true);
    }
    let Some(home) = crate::paths::home_dir() else {
        return Ok(false);
    };
    let xdg_config_home = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
    Ok(daemon::find_services(&home, xdg_config_home)
        .iter()
        .any(daemon::ServiceFiles::runs_mcp_server))
}
