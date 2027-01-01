//! Requests the TUI sends about the session without waiting for its turn:
//! each goes to the session's request queue, and what it answers with
//! arrives as a view. Telling the daemon the session was seen goes past the
//! queue, and nothing shows its answer.

use anyhow::Context as _;

use crate::tui::{
    daemon_requests::{DaemonRequests, SettingsWords, SyncChange},
    missing_hooks::MissingHooksOf,
};
use rho_daemon_link::daemon_client;

use super::{DaemonSession, Target, ToolSources, LOST, NOT_OPENED};

impl DaemonSession {
    /// Whether the session's MCP servers still connect, so a prompt waits.
    /// While the daemon restarts nobody knows yet: the restarted one
    /// connects them again, so a prompt waits until the session attached
    /// there and read them.
    pub(in crate::tui) fn tool_sources_loading(&self) -> bool {
        self.attachment()
            .is_some_and(|attachment| attachment.tool_sources == ToolSources::Loading)
            || matches!(*self.target.borrow(), Target::Reconnecting)
    }

    /// Refuses a request about the session before it opened, and one
    /// once following ended.
    fn ensure_followed(&self) -> anyhow::Result<()> {
        anyhow::ensure!(!self.is_draft(), NOT_OPENED);
        self.ensure_not_ended()
    }

    /// Refuses a request once following ended, saying why it did.
    fn ensure_not_ended(&self) -> anyhow::Result<()> {
        match self.why_ended() {
            Some(why) => anyhow::bail!(why),
            None => Ok(()),
        }
    }

    pub(in crate::tui) fn read_child_sessions(
        &self,
        lookup: crate::tui::child_sessions::Lookup,
    ) -> anyhow::Result<()> {
        self.ensure_followed()?;
        self.requests
            .as_ref()
            .expect("attached session has requests")
            .read_child_sessions(lookup)
    }

    pub(in crate::tui) fn edit_child_sessions(
        &self,
        edit: crate::tui::child_sessions::Edit,
    ) -> anyhow::Result<()> {
        self.ensure_followed()?;
        self.requests
            .as_ref()
            .expect("attached session has requests")
            .edit_child_sessions(edit)
    }

    /// Tells the daemon the person saw the session, which stops other
    /// clients from listing it as unread. After a failure, a reattach says
    /// the session rests again.
    pub(in crate::tui) fn mark_seen(&self) {
        let Target::Attached { link, session } = self.target.borrow().clone() else {
            return;
        };
        tokio::spawn(async move { daemon_client::mark_seen(link.client(), session).await });
    }

    /// Changes which tools of the MCP server `identity` the user says only
    /// read.
    pub(in crate::tui) fn mark_mcp_tools(
        &self,
        identity: String,
        mark: crate::tui::mcp_marks::McpMark,
    ) -> anyhow::Result<()> {
        self.ensure_followed()?;
        self.requests
            .as_ref()
            .expect("attached session has requests")
            .mark_mcp_tools(identity, mark)
    }

    /// How many of those changes the open page shows before they are saved.
    pub(in crate::tui) fn unsaved_marks(&self) -> usize {
        self.requests
            .as_ref()
            .map_or(0, DaemonRequests::unsaved_marks)
    }

    /// Request live inventory without waiting for the active turn.
    pub(in crate::tui) fn request_mcp(&self) -> anyhow::Result<()> {
        self.ensure_followed()?;
        self.requests
            .as_ref()
            .expect("attached session has requests")
            .request_mcp()
    }

    /// Ask the daemon to reload the session's MCP servers, whose answer
    /// arrives as `DaemonView::McpReloaded`; the daemon refuses during a
    /// turn.
    pub(in crate::tui) fn reload_mcp(&self) -> anyhow::Result<()> {
        self.ensure_followed()?;
        self.requests
            .as_ref()
            .expect("attached session has requests")
            .reload_mcp()
    }

    /// Ask which hooks the session runs without, or would once it opens;
    /// they arrive as `DaemonView::MissingHooks`.
    pub(in crate::tui) fn read_missing_hooks(&self, of: MissingHooksOf) {
        if let Some(requests) = &self.requests {
            requests.read_missing_hooks(of);
        }
    }

    /// Ask for a report on the session, which arrives as
    /// `DaemonView::Report`; the daemon refuses during a turn.
    pub(in crate::tui) fn inspect(
        &self,
        report: rho_protocol::SessionReport,
    ) -> anyhow::Result<()> {
        self.ensure_followed()?;
        self.requests
            .as_ref()
            .expect("attached session has requests")
            .inspect(report)
    }

    /// Reload the session's hooks from their files, then ask for its hooks
    /// report, which arrives as `DaemonView::Report`; the daemon refuses
    /// during a turn.
    pub(in crate::tui) fn reload_hooks(&self) -> anyhow::Result<()> {
        self.ensure_followed()?;
        self.requests
            .as_ref()
            .expect("attached session has requests")
            .reload_hooks()
    }

    /// Ask for the daemon's jobs without waiting for the active turn;
    /// they arrive as `DaemonView::Jobs`. Asked of whichever daemon runs once
    /// following ended, and never starts one.
    pub(in crate::tui) fn request_jobs(&self) -> anyhow::Result<()> {
        let requests = self.requests.as_ref().context(LOST)?;
        requests.request_jobs()
    }

    /// Ask for the session's processes, and one's output from a cursor on,
    /// without waiting for the active turn; they arrive as
    /// `DaemonView::Processes`.
    pub(in crate::tui) fn request_processes(
        &self,
        output: Option<rho_protocol::ProcessOutputParams>,
    ) -> anyhow::Result<()> {
        self.ensure_followed()?;
        self.requests
            .as_ref()
            .expect("attached session has requests")
            .request_processes(output)
    }

    /// Ask for the session's ended background work without waiting for the
    /// active turn; it arrives as `BackgroundUpdate::Ended`.
    pub(in crate::tui) fn request_background_ended(&self) -> anyhow::Result<()> {
        self.ensure_followed()?;
        self.requests
            .as_ref()
            .expect("attached session has requests")
            .request_background_ended()
    }

    /// Ask the daemon to stop `item` of the session's background work
    /// without waiting for the active turn. Its `Background` event says the
    /// work ended; a refusal arrives as `BackgroundUpdate::NotStopped`.
    pub(in crate::tui) fn stop_background(
        &self,
        item: rho_protocol::BackgroundItem,
    ) -> anyhow::Result<()> {
        self.ensure_followed()?;
        self.requests
            .as_ref()
            .expect("attached session has requests")
            .stop_background(item)
    }

    /// Rename the session without waiting for the active turn; its
    /// `TitleChanged` event reports the new title.
    pub(in crate::tui) fn rename(&self, title: String) -> anyhow::Result<()> {
        self.ensure_followed()?;
        self.requests
            .as_ref()
            .expect("attached session has requests")
            .rename(title)
    }

    /// Writes settings without waiting for the active turn; how it went
    /// arrives as a view in `words`, and the change itself as
    /// `SettingsChanged`.
    pub(in crate::tui) fn set_config(
        &self,
        params: rho_protocol::ConfigSetParams,
        words: SettingsWords,
    ) -> anyhow::Result<()> {
        self.ensure_not_ended()?;
        self.requests
            .as_ref()
            .expect("attached session has requests")
            .set_config(params, words)
    }

    /// Saves whether projects' hooks are trusted; how it went arrives as a
    /// view in `words`, and the change itself as `SettingsChanged`.
    pub(in crate::tui) fn set_hooks_trust(
        &self,
        trusted: bool,
        words: SettingsWords,
    ) -> anyhow::Result<()> {
        self.ensure_not_ended()?;
        self.requests
            .as_ref()
            .expect("attached session has requests")
            .set_hooks_trust(trusted, words)
    }

    pub(in crate::tui) fn extensions(
        &self,
        ticket: uuid::Uuid,
        request: crate::tui::extensions::Request,
    ) -> anyhow::Result<()> {
        self.ensure_not_ended()?;
        self.requests
            .as_ref()
            .expect("attached session has requests")
            .extensions(ticket, request)
    }

    /// Asks what this machine syncs, which arrives as `DaemonView::Sync`.
    pub(in crate::tui) fn request_sync(&self) -> anyhow::Result<()> {
        self.ensure_not_ended()?;
        self.requests
            .as_ref()
            .expect("attached session has requests")
            .request_sync()
    }

    /// Carries out what a person decided about syncing; what came of it
    /// arrives as a view, and the change itself as `DaemonView::Sync`.
    pub(in crate::tui) fn change_sync(&self, change: SyncChange) -> anyhow::Result<()> {
        self.ensure_not_ended()?;
        self.requests
            .as_ref()
            .expect("attached session has requests")
            .change_sync(change)
    }

    /// Queue a rewind of `checkpoint` held to `tip`, the node its preview
    /// was planned at. A session not opened yet has nothing to rewind.
    pub(in crate::tui) fn rewind(
        &self,
        checkpoint: rho_protocol::TreeNodeId,
        tip: rho_protocol::TreeNodeId,
    ) -> anyhow::Result<()> {
        self.ensure_followed()?;
        self.requests
            .as_ref()
            .expect("attached session has requests")
            .rewind(checkpoint, tip)
    }

    /// Queue a preview of the rewind of `checkpoint`, behind the changes
    /// queued before it, so it plans against what they saved; it arrives
    /// as `DaemonView::RewindPreview`.
    pub(in crate::tui) fn preview_rewind(
        &self,
        checkpoint: rho_protocol::TreeNodeId,
        asked: crate::tui::daemon_events::PreviewAsked,
    ) -> anyhow::Result<()> {
        self.ensure_followed()?;
        self.requests
            .as_ref()
            .expect("attached session has requests")
            .preview_rewind(checkpoint, asked)
    }

    /// Queue a change without waiting for the active turn to release it.
    /// Before the session opened, the draft takes it. A setting the daemon
    /// takes counts as chosen, so `/new` carries it on.
    pub(in crate::tui) fn configure(
        &mut self,
        change: rho_protocol::SessionChange,
        made_on: Option<std::sync::Arc<rho_sessions::config::Config>>,
    ) -> anyhow::Result<()> {
        if self.is_draft() {
            self.configure_draft(change, made_on);
            return Ok(());
        }
        self.ensure_not_ended()?;
        let pinned = match change {
            rho_protocol::SessionChange::PersistentReasoning { .. } => Some(self.live_link()?),
            _ => None,
        };
        self.requests
            .as_ref()
            .expect("attached session has requests")
            .configure(change, made_on, pinned)
    }
}
