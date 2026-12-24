//! Following another daemon session in this TUI: `/new`, `/resume`, a
//! `/sessions` pick, and those of `session_attach`.
//!
//! The session to follow opens on a connection of its own before anything
//! here changes, so a refusal leaves the TUI on the session it had; a new
//! one only connects there, as its first prompt opens it. Then the TUI
//! detaches from the old session, which cancels nothing, and the screen
//! resets. A resumed session's attach replays its conversation as a first
//! attach does. A session of another workspace, as `/jobs` attaches to,
//! moves the TUI to that workspace before its replay shows.
//!
//! A turn under way goes on in the daemon, its open approvals and questions
//! with it, which show again on return. What only this TUI holds comes back
//! on return too: the unsent text, with the queued messages above it
//! (`drafts`), and the side chat. Nothing sends in a session that is not
//! followed. A switch that would lose something else is refused, and says
//! what to do first ([`App::ensure_nothing_lost`]).

use std::path::PathBuf;

use super::{
    app_state::TurnUi, daemon_launch::DaemonTarget, idle_input::HeldOrigin, palette::PaletteCaches,
    program_status::ProgramStatus, request_focus::RequestFocus, sessions_hub_tasks::plural, App,
    ComposerMode, DaemonSession, DefaultTerminal, InputSubmissionMode,
};
use crate::{
    drafts::DraftOwner,
    session::{Session, SessionTarget},
};

impl App {
    /// Clears what the screen holds of the session it showed, for one that
    /// starts empty or is about to replay.
    pub(super) fn reset_session_view(
        &mut self,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<()> {
        self.input_ui.set_composer(ComposerMode::Input);
        *self.input_ui.request_focus_mut() = RequestFocus::default();
        self.clear_message_box();
        self.input_ui.set_command_palette_dismissed(false);
        self.clamp_command_selection();
        self.start_follow_ups = false;
        self.pending_input_changed();
        self.reset_streams();
        self.end_busy_ui();
        self.turn = TurnUi::default();
        self.reset_usage();
        self.usage.current_context = None;
        self.set_history_entries(Vec::new());
        self.history.set_images_dirty_from(None);
        self.history.lines_mut().invalidate_from(0);
        self.scroll_history_to_bottom();
        self.clamp_history_scroll_for_terminal(terminal)?;
        Ok(())
    }

    pub(super) fn clear_message_box(&mut self) {
        self.input_ui.clear_text();
        self.input_ui.clear_paste_segments();
        self.input_ui.set_shell_mode(None);
        self.input_ui
            .set_submission_mode(InputSubmissionMode::ParseCommands);
        self.input_ui.reset_history_navigation();
        self.input_ui.set_cursor(0);
        self.cancel_all_pending_attachments();
        self.input_ui.clear_attachments();
    }

    /// Refuses to leave the followed session while that would lose something
    /// no session keeps.
    fn ensure_nothing_lost(&self) -> anyhow::Result<()> {
        let works =
            self.daemon_turn_runs() || !self.held_turns.is_empty() || !self.pending.is_empty();
        // Only `/new` leaves an unsaved session (`ensure_resume_saves`), and
        // between turns it says the person is done with it.
        anyhow::ensure!(
            !(self.info.session.no_save && works),
            "this session is not saved and would be lost"
        );
        // A session not opened yet can still be picked for it.
        anyhow::ensure!(
            self.info.session.startup_prompt.is_none() || self.info.session.daemon.id().is_none(),
            "wait for the launch prompt to be sent first"
        );
        anyhow::ensure!(
            self.pending_inline_shells.is_empty(),
            "stop the ! command first, or wait for it"
        );
        anyhow::ensure!(
            !self.daemon_login_pending(),
            "finish or cancel the sign-in first"
        );
        anyhow::ensure!(
            !self.input_ui.has_pending_attachments(),
            "wait for the attachment to load first"
        );
        anyhow::ensure!(
            !matches!(
                self.input_ui.request_or_composer(),
                ComposerMode::Questionnaire(form) if form.has_answers()
            ),
            "answer the question first"
        );
        anyhow::ensure!(
            !self
                .held_turns
                .iter()
                .any(|held| held.origin == HeldOrigin::WorkflowHub),
            "wait for the workflow to start first"
        );
        let daemon = &self.info.session.daemon;
        // Once the session ended, nothing reads the answer any more.
        let child_change_waits = self.child_sessions.saving && !daemon.ended();
        anyhow::ensure!(
            !daemon.leaving_drops_a_change() && !child_change_waits,
            "wait for the queued changes to apply first"
        );
        Ok(())
    }

    /// Follows `opened` instead of the session followed now, whose unsent
    /// text and queued messages become its draft. Returns how many messages
    /// were queued.
    fn leave_for(&mut self, opened: DaemonSession) -> usize {
        self.join_folder_draft();
        self.keep_draft();
        // Part of the draft now.
        self.drafts.aside = None;
        let queued = self.queued_messages();
        self.held_turns.clear();
        self.pending = Default::default();
        let side_chat = self.take_side_chat();
        let turn_runs = self.daemon_turn_runs();
        let left = std::mem::replace(&mut self.info.session.daemon, opened);
        // Else not opened yet, or deleted by another client: its folder's
        // draft has all there is.
        if let Some(id) = left.id().filter(|_| left.keeps_file()) {
            if turn_runs {
                // Not its folder's any more, saved yet or not: the next new
                // session there is another.
                self.save_draft_as(DraftOwner::session(id));
            }
            if let Some(side_chat) = side_chat {
                self.left_side_chats.insert(id.to_owned(), side_chat);
            }
        }
        self.leave_draft();
        tokio::spawn(left.detach());
        queued
    }

    /// Follows `target` in place of the daemon session followed now, or
    /// keeps that one when `target` cannot be opened here, or when leaving
    /// would lose something. Then the status says `done`, or how many queued
    /// messages the session left keeps as its draft.
    pub(super) async fn switch_daemon_session(
        &mut self,
        target: DaemonTarget,
        done: &str,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<()> {
        self.flush_pending_paste_burst();
        self.ensure_nothing_lost()?;
        let followed = &self.info.session.daemon;
        if let DaemonTarget::Resume(id) = &target {
            if followed.id() == Some(id.as_str()) && !followed.ended() {
                self.set_status(done);
                return Ok(());
            }
        }
        let opened = followed.open_sibling(target).await?;
        // Boxed: it holds the most of any step, and runs inside a turn's.
        let queued = Box::pin(self.follow_opened(opened, terminal)).await?;
        if queued > 0 {
            let queued = plural(queued, "queued message");
            self.set_status(format!("{queued} kept as draft"));
        } else {
            self.set_status(done);
        }
        Ok(())
    }

    /// Returns how many queued messages the session left keeps as its draft.
    async fn follow_opened(
        &mut self,
        opened: DaemonSession,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<usize> {
        anyhow::ensure!(
            self.take_back_unread(terminal).await?,
            "the turn is ending; try again in a moment"
        );
        self.info.session.session_id = opened.saved_id().map(str::to_owned);
        let queued = self.leave_for(opened);
        self.drop_daemon_inputs();
        let workspace = self.info.session.daemon.workspace().to_path_buf();
        if workspace != self.info.runtime.cwd {
            self.move_to_workspace(workspace);
        }
        self.reset_pull_requests();
        self.sessions_hub_state.clear();
        self.daemon_option_requests = Default::default();
        self.child_sessions = Default::default();
        self.persistent_reasoning = None;
        self.launch_switch = None;
        self.daemon_title = None;
        self.awaited_daemon_report = None;
        self.reset_daemon_mcp_offers();
        self.reset_command_refresh();
        self.clear_tool_sources_loading_activity();
        self.reset_daemon_rail();
        self.drop_daemon_login();
        self.reset_session_view(terminal)?;
        // A new session sends no reset replay to clear what the old one
        // left, such as its checklist, until its first prompt opens it.
        self.clear_daemon_transcript();
        self.turn_finished_attention = false;
        self.settled_program_status = ProgramStatus::Idle;
        self.notifier.turn_ended(None);
        let id = self.info.session.daemon.id();
        self.side_chat = id.and_then(|id| self.left_side_chats.remove(id));
        self.restore_draft();
        // What the attach answered with, the session's options among it:
        // a session at rest sends nothing more until it is prompted.
        self.show_taken_daemon_views(terminal).await?;
        if !self.daemon_turn_runs() {
            self.report_resting_herdr_state().await;
        }
        self.sync_herdr_session().await;
        Ok(queued)
    }

    /// Points what this TUI resolves against its workspace at `workspace`,
    /// the followed session's, keeping `info.runtime.cwd` equal to
    /// `DaemonSession::workspace`: the files and skills it looks up, and
    /// the status line's directory and branch.
    fn move_to_workspace(&mut self, workspace: PathBuf) {
        self.statusline.move_to(workspace.clone());
        self.info.runtime.cwd = workspace;
        self.palette_caches = PaletteCaches::default();
    }

    /// Follows the saved session `id` names, resolved as `--resume` does,
    /// when it is of this TUI's workspace.
    pub(super) async fn resume_daemon_session(
        &mut self,
        id: &str,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<()> {
        let target = Session::resolve_target(&self.info.runtime.cwd, id)?;
        // An id lookup can find a session saved under another project;
        // refused before the daemon opens it.
        self.ensure_this_project(&target.cwd)?;
        self.resume_daemon_target(target, terminal).await
    }

    /// Follows the saved session `target`, in whichever workspace it was
    /// saved.
    pub(super) async fn resume_daemon_target(
        &mut self,
        target: SessionTarget,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<()> {
        // It runs as the agent it was saved as, so a launch that named an
        // agent resumes only that agent's sessions, as at startup.
        if let Some(definition) = &self.info.session.resume_launch.definition {
            Session::validate_launch_agent_of(&target, definition)?;
        }
        let short = super::session_picker::short_session_id(&target.id);
        self.switch_daemon_session(
            DaemonTarget::Resume(rho_protocol::SessionId::new(target.id)),
            &format!("resumed session {short}"),
            terminal,
        )
        .await
    }
}
