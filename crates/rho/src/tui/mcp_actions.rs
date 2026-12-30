//! The `/mcp` command: show configured servers and session load status;
//! with `reload`, reconcile the session's servers with config; with
//! `login <server>`, sign a server in, which only this command starts.

use std::sync::Arc;

use rho_protocol::SessionMcpReloadOutcome;

use super::{
    mcp_marks::{McpPage, McpReloaded, McpServers, ServerChoice, ServerPage, ServerView},
    mcp_picker,
    picker::PickerTurn,
    App, ComposerMode, DefaultTerminal, StatusSource, UiPicker,
};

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
    pub(super) fn show_daemon_mcp(&mut self, result: Result<Box<McpServers>, String>) {
        let inventory = result.as_ref().map(|servers| &servers.inventory);
        if self.apply_doctor_mcp(inventory.map_err(String::as_str)) {
            return;
        }
        // The open page already shows marks that are still being saved, which
        // these servers may lack. Those read after the last mark replace them.
        if result.is_ok() && self.info.session.daemon.unsaved_marks() > 0 {
            return;
        }
        // A late response must not reopen a dismissed picker.
        let open = self.open_mcp_picker();
        match result {
            Ok(servers) => {
                let Some(open) = open else { return };
                let loaded = matches!(open.mcp_page(), Some(McpPage::Loading));
                let picker = refreshed(open, &Arc::new(*servers));
                self.input_ui.set_composer(ComposerMode::Picker(picker));
                if loaded {
                    self.set_status("mcp servers");
                }
            }
            Err(error) => {
                if open.is_some() {
                    self.input_ui.set_composer(ComposerMode::Input);
                }
                self.insert_entry(&super::Entry::Error(error));
            }
        }
    }

    /// Shows the servers read after a mark, and why it was not saved, if it
    /// was not.
    pub(super) fn show_daemon_mcp_marked(
        &mut self,
        refused: Option<String>,
        servers: Result<Box<McpServers>, String>,
    ) {
        let Some(why) = refused else {
            return self.show_daemon_mcp(servers);
        };
        if servers.is_ok() {
            self.show_daemon_mcp(servers);
        } else if self.open_mcp_picker().is_some() {
            // The page shows a mark that isn't saved, and what refused it
            // keeps the servers from being read too.
            self.input_ui.set_composer(ComposerMode::Input);
        }
        self.show_mark_error(&why);
    }

    fn show_mark_error(&mut self, why: &str) {
        self.show_settings_error(format!("could not save which tools only read: {why}"));
    }

    /// The open page of `/mcp`, if one is open.
    fn open_mcp_picker(&self) -> Option<&UiPicker> {
        match self.input_ui.composer() {
            ComposerMode::Picker(picker) => picker.mcp_page().is_some().then_some(picker),
            _ => None,
        }
    }

    /// Does what Enter does on the row `value` of `page`.
    pub(super) fn commit_mcp_page(
        &mut self,
        page: McpPage,
        value: &str,
        turn: PickerTurn,
    ) -> anyhow::Result<()> {
        let (servers, page) = match page {
            McpPage::Loading => return self.handle_picker_escape(turn == PickerTurn::DuringTurn),
            McpPage::Servers(servers) => {
                let Some(page) = servers.page_of(value, /*shown*/ None) else {
                    return self.handle_picker_escape(turn == PickerTurn::DuringTurn);
                };
                self.open_mcp_server_page(&servers, page);
                return Ok(());
            }
            McpPage::Server(servers, page) => (servers, page),
        };
        let tools = ServerPage {
            view: ServerView::Tools,
            ..page.clone()
        };
        match servers.choose(&page, value) {
            ServerChoice::Back => {
                self.pop_picker_level();
            }
            ServerChoice::ShowTools => self.open_mcp_server_page(&servers, tools),
            ServerChoice::Mark(mark) => {
                let marked = Arc::new(servers.with_mark(&page.identity, &mark));
                let daemon = &self.info.session.daemon;
                match daemon.mark_mcp_tools(page.identity, mark) {
                    Ok(()) => self.open_mcp_server_page(&marked, tools),
                    Err(error) => {
                        self.open_mcp_server_page(&servers, tools);
                        self.show_mark_error(&error.to_string());
                    }
                }
            }
            ServerChoice::OnlyWithServer => {
                self.set_status("only the whole server can mark this tool");
            }
            ServerChoice::WholeServerIsOn => self.set_status("the whole server is on"),
        }
        Ok(())
    }

    /// Opens `page` over the servers, whose cursor stays where it was.
    fn open_mcp_server_page(&mut self, servers: &Arc<McpServers>, page: ServerPage) {
        let Some(open) = self.open_mcp_picker() else {
            return;
        };
        let parent = refreshed_servers(open, servers);
        // The tools marked again keep their cursor; another page has its own.
        let reopened = matches!(open.mcp_page(), Some(McpPage::Server(_, shown)) if *shown == page);
        let Some(mut picker) = servers.server_picker(page) else {
            return;
        };
        if reopened {
            keep_cursor(&mut picker, open);
        }
        self.set_status_quiet(picker.title.clone());
        self.input_ui
            .set_composer(ComposerMode::Picker(picker.with_parent(parent)));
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
        if self.open_mcp_picker().is_some() {
            if let Err(error) = self.info.session.daemon.request_mcp() {
                self.insert_entry(&unreadable(&error));
            }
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
                self.set_status(format!("usage: {}", rho_sessions::commands::MCP_USAGE));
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
            Err(error) => self.insert_entry(&unreadable(&error)),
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
    pub(super) fn show_daemon_mcp_reloaded(&mut self, result: Result<McpReloaded, String>) {
        let McpReloaded { outcome, servers } = match result {
            Ok(reloaded) => reloaded,
            Err(error) => {
                return self.show_daemon_mcp(Err(format!("could not reload MCP servers: {error}")))
            }
        };
        let entry = match outcome {
            SessionMcpReloadOutcome::Reloaded {
                kept,
                started,
                stopped,
            } => super::Entry::Notice(reload_summary(&kept, &started, &stopped)),
            SessionMcpReloadOutcome::Refused { reason } => {
                super::Entry::Error(format!("could not reload MCP servers: {reason}"))
            }
            // `Unknown`, and whatever a newer daemon adds.
            _ => super::Entry::Error(
                "could not reload MCP servers: this rho does not know the daemon's answer"
                    .to_owned(),
            ),
        };
        self.insert_entry(&entry);
        self.show_daemon_mcp(servers);
    }
}

fn unreadable(error: &anyhow::Error) -> super::Entry {
    super::Entry::Error(format!("could not read session MCP inventory: {error}"))
}

/// The page `open` with `servers` in place of those it shows, or the
/// servers when its server has no tools left to show. The cursors stay, and
/// so does an error the page shows.
fn refreshed(open: &UiPicker, servers: &Arc<McpServers>) -> UiPicker {
    let mut parent = refreshed_servers(open, servers);
    let Some(McpPage::Server(_, shown)) = open.mcp_page() else {
        parent.keep_error_of(open);
        return parent;
    };
    let page = servers.page_of(&shown.identity, Some(shown.view));
    // Rows of another view mean something else, so it has its own cursor.
    let same_view = page.as_ref() == Some(shown);
    match page.and_then(|page| servers.server_picker(page)) {
        Some(mut picker) => {
            if same_view {
                keep_cursor(&mut picker, open);
            }
            picker.keep_error_of(open);
            picker.with_parent(parent)
        }
        None => {
            parent.keep_error_of(open);
            parent
        }
    }
}

/// The servers `open` is, or was opened from, with `servers` in place of
/// those they show.
fn refreshed_servers(open: &UiPicker, servers: &Arc<McpServers>) -> UiPicker {
    let mut picker = mcp_picker::picker(servers);
    if let Some(shown) = open.with_parents().last() {
        keep_cursor(&mut picker, shown);
    }
    picker
}

/// Leaves `picker` on the row and filter of `shown`.
fn keep_cursor(picker: &mut UiPicker, shown: &UiPicker) {
    let selected = shown.selected_item().map(|item| item.value.as_str());
    picker.restore_cursor_on(&shown.cursor(), selected);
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
