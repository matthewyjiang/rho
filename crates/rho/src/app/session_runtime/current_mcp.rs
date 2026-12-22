//! The MCP servers of an agent that a session starts: those `config.toml`
//! names as the agent starts, as a new session's are, not the copy its
//! parent opened with. Stored secrets are read as a server starts and are
//! keyed by its name alone, so a server an old copy names could be sent a
//! secret stored for the place it has since moved to.

use std::path::Path;

use crate::{config::Config, tools::mcp::config::McpConfig};

/// The `[mcp]` servers a config file names now.
pub(crate) struct CurrentMcp {
    /// None when the file does not load: never an earlier copy's.
    pub(crate) servers: McpConfig,
    /// Why there are none, for the agent's session to show, when the file
    /// does not load.
    pub(crate) notice: Option<String>,
}

impl CurrentMcp {
    /// Reads the file at `config_path`. Its warnings were shown when the
    /// process or the parent session read it.
    pub(crate) fn read(config_path: &Path) -> Self {
        match Config::load_with_warnings(config_path) {
            Ok((config, _)) => Self {
                servers: config.mcp,
                notice: None,
            },
            Err(error) => {
                let notice =
                    format!("could not start the MCP servers config.toml names: {error:#}");
                tracing::warn!("{notice}");
                Self {
                    servers: McpConfig::default(),
                    notice: Some(notice),
                }
            }
        }
    }
}
