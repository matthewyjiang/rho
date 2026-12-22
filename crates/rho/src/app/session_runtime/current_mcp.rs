//! The MCP servers of an agent that a session starts: those `config.toml`
//! names as the agent starts, as a new session's are, not the copy its
//! parent opened with. Stored secrets are read as a server starts and are
//! keyed by its name alone, so a server an old copy names could be sent a
//! secret stored for the place it has since moved to.

use std::path::Path;

use crate::{config::Config, tools::mcp::config::McpConfig};

/// The `[mcp]` servers a config file names now.
pub(crate) struct CurrentMcp {
    /// Empty when the file does not load: never an earlier copy's.
    pub(crate) servers: McpConfig,
    /// Why there are none, for the agent's session to show, when the file
    /// does not load.
    pub(crate) notice: Option<String>,
}

impl CurrentMcp {
    /// Reads the file at `config_path`. No config warning concerns `[mcp]`,
    /// so its warnings are left to whoever reads the rest.
    pub(crate) fn read(config_path: &Path) -> Self {
        match Config::load_with_warnings(config_path) {
            Ok((config, _)) => Self {
                servers: config.mcp,
                notice: None,
            },
            // Without the error, which quotes the line that failed to
            // parse: one of `[mcp]`'s may hold a secret, and the notice is
            // saved.
            Err(_) => {
                let path = crate::paths::without_verbatim_prefix(config_path.to_path_buf());
                let path = path.display();
                let notice = format!(
                    "could not start the config's MCP servers: {path} does not load; run `rho --config \"{path}\" mcp list` to see why"
                );
                tracing::warn!("{notice}");
                Self {
                    servers: McpConfig::default(),
                    notice: Some(notice),
                }
            }
        }
    }
}
