//! The MCP servers of an agent that a session starts: those `config.toml`
//! names as the agent starts, as a new session's are, not the copy its
//! parent opened with. Stored secrets are read as a server starts and are
//! keyed by its name alone, so a server an old copy names could be sent a
//! secret stored for the place it has since moved to.

use std::path::Path;

use crate::{config::mcp::McpConfig, config::Config};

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
            // Names the command rather than list every problem of the file,
            // most of which do not concern `[mcp]`.
            Err(error) => {
                let path =
                    rho_other_agents::paths::without_verbatim_prefix(config_path.to_path_buf());
                let path = path.display();
                let why = if crate::settled_file::is_still_saving(&error) {
                    format!("{path} is still being saved")
                } else {
                    format!(
                        "{path} does not load; run `rho --config \"{path}\" mcp list` to see why"
                    )
                };
                let notice = format!("could not start the config's MCP servers: {why}");
                tracing::warn!(target: "rho_coding_agent::app::session_runtime::current_mcp", "{notice}");
                Self {
                    servers: McpConfig::default(),
                    notice: Some(notice),
                }
            }
        }
    }
}
