//! The `/mcp` command: show configured servers and session load status;
//! with `reload`, reconcile the session's servers with config; with
//! `login <server>`, sign a server in, which only this command starts.

use super::{mcp_picker, App, ComposerMode, DefaultTerminal, StatusSource};

/// What `/mcp`'s arguments ask for.
pub(super) enum McpCommand<'a> {
    /// The server list.
    Inventory,
    /// Reconciling the session's servers with config.
    Reload,
    /// Signing server `0` in.
    Login(&'a str),
    /// Arguments it does not take.
    Usage,
}

impl<'a> McpCommand<'a> {
    pub(super) fn parse(args: &'a str) -> Self {
        let mut words = args.split_whitespace();
        match (words.next(), words.next(), words.next()) {
            (None, _, _) => Self::Inventory,
            (Some("reload"), None, _) => Self::Reload,
            (Some("login"), Some(server), None) => Self::Login(server),
            _ => Self::Usage,
        }
    }
}

impl App {
    pub(super) fn show_daemon_mcp(
        &mut self,
        result: Result<Box<rho_protocol::SessionMcpInventory>, String>,
    ) {
        if self.apply_doctor_mcp(result.as_deref().map_err(String::as_str)) {
            return;
        }
        let open = matches!(self.input_ui.composer(), ComposerMode::Picker(picker) if picker.is_mcp_inventory());
        match result {
            Ok(inventory) if open => {
                self.input_ui
                    .set_composer(ComposerMode::Picker(mcp_picker::picker(&inventory)));
                self.set_status("mcp servers");
            }
            Ok(_) => {} // A late response must not reopen a dismissed picker.
            Err(error) => {
                if open {
                    self.input_ui.set_composer(ComposerMode::Input);
                }
                self.insert_entry(&super::Entry::Error(error));
            }
        }
    }

    /// Whether the session's tool sources still load, so a prompt waits.
    pub(super) fn tool_sources_pending(&self) -> bool {
        self.info.session.daemon.tool_sources_loading()
    }

    /// The session's MCP servers stopped connecting: held prompts may go
    /// and an open `/mcp` shows where the servers ended up. The session
    /// already counts them loaded by the time it sends the view.
    pub(super) fn show_daemon_tool_sources_loaded(&mut self) {
        if self.status_source == StatusSource::ToolSourcesLoading {
            self.set_status_quiet("");
        }
        self.clear_tool_sources_loading_activity();
        if matches!(
            self.input_ui.composer(),
            ComposerMode::Picker(picker) if picker.is_mcp_inventory()
        ) {
            self.open_mcp_inventory();
        }
    }

    /// Runs `/mcp` as `command` asks.
    pub(super) async fn execute_mcp_command(
        &mut self,
        command: McpCommand<'_>,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<()> {
        match command {
            McpCommand::Inventory => self.open_mcp_inventory(),
            McpCommand::Reload => self.reload_mcp_servers(),
            McpCommand::Login(server) => return self.start_mcp_login(server, terminal).await,
            McpCommand::Usage => {
                self.set_status(format!("usage: {}", crate::commands::MCP_USAGE));
            }
        }
        Ok(())
    }

    fn open_mcp_inventory(&mut self) {
        match self.info.session.daemon.request_mcp() {
            Ok(()) => {
                self.input_ui
                    .set_composer(ComposerMode::Picker(mcp_picker::loading()));
                self.set_status("loading session MCP inventory");
            }
            Err(error) => self.insert_entry(&super::Entry::Error(format!(
                "could not read session MCP inventory: {error}"
            ))),
        }
    }

    fn reload_mcp_servers(&mut self) {
        match self.info.session.daemon.reload_mcp() {
            Ok(()) => {
                self.input_ui
                    .set_composer(ComposerMode::Picker(mcp_picker::loading()));
                self.set_status("reloading MCP servers");
            }
            Err(error) => self.insert_entry(&super::Entry::Error(format!(
                "could not reload MCP servers: {error}"
            ))),
        }
    }

    /// Shows what `/mcp reload` did, then the inventory it left.
    pub(super) fn show_daemon_mcp_reloaded(
        &mut self,
        result: Result<Box<rho_protocol::SessionMcpReloadResponse>, String>,
    ) {
        let response = match result {
            Ok(response) => *response,
            Err(error) => {
                return self.show_daemon_mcp(Err(format!("could not reload MCP servers: {error}")))
            }
        };
        let entry = match response.outcome {
            rho_protocol::SessionMcpReloadOutcome::Reloaded {
                kept,
                started,
                stopped,
            } => super::Entry::Notice(reload_summary(&kept, &started, &stopped)),
            rho_protocol::SessionMcpReloadOutcome::Refused { reason } => {
                super::Entry::Error(format!("could not reload MCP servers: {reason}"))
            }
            // `Unknown`, and whatever a newer daemon adds.
            _ => super::Entry::Error(
                "could not reload MCP servers: this rho does not know the daemon's answer"
                    .to_owned(),
            ),
        };
        self.insert_entry(&entry);
        self.show_daemon_mcp(Ok(Box::new(response.inventory)));
    }
}

/// The notice `/mcp reload` leaves: which servers it started, stopped, and
/// kept.
fn reload_summary(kept: &[String], started: &[String], stopped: &[String]) -> String {
    let parts: Vec<String> = [("started", started), ("stopped", stopped), ("kept", kept)]
        .into_iter()
        .filter(|(_, servers)| !servers.is_empty())
        .map(|(verb, servers)| format!("{verb} {}", servers.join(", ")))
        .collect();
    if parts.is_empty() {
        "reloaded MCP servers: none configured".to_owned()
    } else {
        format!("reloaded MCP servers: {}", parts.join("; "))
    }
}
