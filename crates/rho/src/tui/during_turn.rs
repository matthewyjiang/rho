//! Input and command handling while a model turn is running.
//!
//! Owns key routing, what Enter and the queue key send, during-turn slash commands,
//! running picker/config overlays, and terminal event routing for the live
//! turn loop.

use std::time::Instant;

use crate::tui::DefaultTerminal;
use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use super::{
    activity::LoadingSpinner,
    command_palette::CommandPaletteKeyOutcome,
    commands::{self, CommandId, CommandInvocation},
    composer_buffer::ComposerEditKey,
    daemon_gate::SlashWord,
    keybindings::RunningKey,
    App, ApprovalKeyOutcome, ComposerMode, InputSubmissionMode, PasteSegment, QueuedPrompt,
    StreamControl,
};

/// What Esc does in the live TUI.
///
/// Visible or focused overlays and non-input composer modes own Esc first,
/// matching during-turn key routing, so background pending inline shells and
/// shell mode cannot steal a key the overlay would handle. An approval or a
/// question took its Esc before this ([`App::settle_request_key`]). Event
/// handling and the empty-composer hint share this so chrome never advertises
/// abort unless Esc would actually interrupt through the composer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RunningEscapeAction {
    CancelInlineShells,
    ExitShellMode,
    /// The focused composer owns Esc; use the normal key-routing chain.
    FocusedComposer,
    AbortTurn,
}

pub(super) enum RunningTerminalError {
    Recoverable(rho_providers::model::ModelError),
    Terminal(anyhow::Error),
}

impl From<std::io::Error> for RunningTerminalError {
    fn from(error: std::io::Error) -> Self {
        Self::Terminal(error.into())
    }
}

impl From<rho_providers::model::ModelError> for RunningTerminalError {
    fn from(error: rho_providers::model::ModelError) -> Self {
        Self::Recoverable(error)
    }
}

impl App {
    pub(super) async fn handle_key_during_turn(
        &mut self,
        key: KeyEvent,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<()> {
        if self.monitor_key(key, terminal).await? {
            return Ok(());
        }
        if self.handle_sessions_key(key) || self.handle_paste_burst_key(key) {
            return Ok(());
        }

        if self.handle_pending_input_key(key) {
            return Ok(());
        }

        let size = terminal.size()?;
        let width = usize::from(size.width);
        let height = self.request_viewport_height(width, usize::from(size.height));
        match self.handle_approval_key(key, width, height)? {
            ApprovalKeyOutcome::Ignored => {}
            ApprovalKeyOutcome::Handled => return Ok(()),
        }
        if self.handle_secret_ask_key(key) {
            return Ok(());
        }
        if self.handle_running_choice_key(key, terminal).await? {
            return Ok(());
        }

        if self.handle_plan_scroll_key(key) {
            return Ok(());
        }
        if self.handle_history_key(key, terminal)? {
            return Ok(());
        }
        if self.handle_transcript_search_key(key) {
            return Ok(());
        }
        if self.handle_card_key(key, terminal)? {
            return Ok(());
        }
        if self.handle_surface_key(key).await {
            return Ok(());
        }
        // A login's prompt stays reachable through a turn another client
        // started, after the keys idle input also handles first.
        if self.handle_pending_login_key(key, terminal).await? {
            return Ok(());
        }

        if self.handle_questionnaire_transcript_key(key, terminal)? {
            return Ok(());
        }
        if self.handle_questionnaire_key(key)? {
            return Ok(());
        }
        if self.handle_text_input_key(key, terminal).await? {
            return Ok(());
        }
        if self.handle_running_picker_key(key, terminal).await? {
            return Ok(());
        }
        if self.handle_panel_overlay_key(key, terminal) {
            self.open_from_sessions_view(terminal).await;
            return Ok(());
        }
        if self.handle_side_chat_key(key, terminal) {
            return Ok(());
        }
        match self.handle_command_palette_key(key) {
            CommandPaletteKeyOutcome::Ignored => {}
            CommandPaletteKeyOutcome::Handled => return Ok(()),
            CommandPaletteKeyOutcome::Submit => {
                self.submit_during_turn(terminal).await?;
                return Ok(());
            }
        }
        if self.handle_request_tab(key, Instant::now()) {
            return Ok(());
        }
        if self.handle_file_palette_key(key)? {
            return Ok(());
        }
        if self.handle_vim_key(key) {
            return Ok(());
        }
        // Same order as the idle composer: pin cycle wins when a user binds
        // `cycle_pinned_model` onto a key that `handle_configurable_*` also
        // owns (for example Ctrl-P rebound to `toggle_tool_output`).
        if crate::keybindings::ReservedComposerKey::from_key(key)
            == Some(crate::keybindings::ReservedComposerKey::ReasoningCycle)
        {
            self.cycle_daemon_reasoning()?;
            return Ok(());
        }
        if self.handle_favorite_cycle_key(key)? {
            return Ok(());
        }
        match self.handle_configurable_running_key(key, terminal)? {
            RunningKey::Unbound => {}
            RunningKey::Handled => return Ok(()),
            RunningKey::QueuePrompt => {
                self.queue_prompt_after_turn(terminal).await?;
                self.input_ui.clear_paste_burst();
                self.ctrl_c_streak = 0;
                return Ok(());
            }
            RunningKey::NewSession => return self.execute_new_command(terminal).await,
        }

        if let Some(edit) = ComposerEditKey::from_key(key) {
            self.apply_input_edit_key(edit);
            self.ctrl_c_streak = 0;
            self.clamp_command_selection();
            self.clamp_file_selection();
            return Ok(());
        }
        match (key.modifiers, key.code) {
            (KeyModifiers::CONTROL, KeyCode::Char('c')) => {
                if self.ctrl_c_streak == 0 {
                    self.clear_submitted_input();
                    self.input_ui
                        .set_submission_mode(InputSubmissionMode::ParseCommands);
                    self.notify_status("input cleared; press Ctrl+C again to quit");
                    self.ctrl_c_streak = 1;
                } else {
                    self.should_quit = true;
                }
            }
            (_, KeyCode::Enter) => {
                self.submit_during_turn(terminal).await?;
                self.ctrl_c_streak = 0;
            }
            _ => {
                self.input_ui.clear_paste_burst();
                self.ctrl_c_streak = 0;
            }
        }
        self.clamp_command_selection();
        self.clamp_file_selection();
        Ok(())
    }

    pub(super) async fn submit_during_turn(
        &mut self,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<()> {
        if self.submission_waits_for_attachments() || !self.may_send_message_box(terminal).await? {
            return Ok(());
        }
        let prompt = self.expanded_input().trim().to_string();
        let display_prompt = self.input_ui.text().to_string();
        let paste_segments = self.input_ui.paste_segments().to_vec();
        if prompt.is_empty()
            && self.input_ui.attachment_slots().is_empty()
            && self.input_ui.shell_mode().is_none()
        {
            self.clear_submitted_input();
            return Ok(());
        }
        if let Some((mode, command)) = self.shell_submission() {
            if !self.input_ui.paste_segments().is_empty() {
                return self.block_pasted_inline_shell();
            }
            self.clear_submitted_input();
            self.start_inline_shell(mode, command)?;
            return Ok(());
        }

        let parsed = self.parse_input_command();
        let slash_word = match &parsed {
            Err(commands::CommandParseError::Unknown(name)) => Some(self.slash_word(name)),
            Ok(_) => None,
        };
        // The composer keeps what is not sent, attachments and all.
        match &slash_word {
            Some(SlashWord::Unsettled) => return Ok(()),
            Some(SlashWord::Refused(notice)) => {
                self.refuse_slash_word(notice.clone());
                return Ok(());
            }
            Some(SlashWord::Skill(_)) => {
                self.set_status("/skill is unavailable while a model turn is running");
                return Ok(());
            }
            Some(SlashWord::Command | SlashWord::Message) | None => {}
        }
        if let Ok(Some(invocation)) = &parsed {
            if self.refuse_command_during_turn(invocation) {
                return Ok(());
            }
        }
        // What the daemon runs as a prompt, a steer or a queued message, takes
        // the composer's attachments with it.
        let media = self
            .input_ui
            .take_ready_media()
            .expect("pending attachments block submission");
        match parsed {
            Ok(Some(invocation)) => {
                self.clear_submitted_input();
                // A command the daemon runs is queued as typed, with the
                // pasted body its parsed arguments only mark.
                if super::daemon_gate::command_route(invocation.id)
                    == super::daemon_gate::CommandRoute::Prompt
                {
                    let prompt = QueuedPrompt {
                        prompt,
                        display_prompt,
                        paste_segments,
                        media,
                    };
                    return self.queue_prompt(prompt, terminal).await;
                }
                self.execute_command_during_turn(invocation, terminal)
                    .await?;
            }
            Err(_) if matches!(slash_word, Some(SlashWord::Command)) => {
                let prompt = QueuedPrompt {
                    prompt,
                    display_prompt,
                    paste_segments,
                    media,
                };
                self.queue_prompt(prompt, terminal).await?;
            }
            Ok(None) | Err(_) => {
                self.queue_steering_prompt(prompt, display_prompt, paste_segments, media)?;
            }
        }
        Ok(())
    }

    pub(super) fn queue_steering_prompt(
        &mut self,
        prompt: String,
        display_prompt: String,
        paste_segments: Vec<PasteSegment>,
        media: Vec<super::ChatMedia>,
    ) -> anyhow::Result<()> {
        self.reset_input_history_navigation();
        self.clear_submitted_input();
        self.pending.steering_prompts_mut().push_back(QueuedPrompt {
            prompt,
            display_prompt,
            paste_segments,
            media,
        });
        self.select_pending_recall_target();
        self.set_status(format!(
            "queued steer {} for after the current assistant turn",
            self.pending.steering_prompts().len()
        ));
        Ok(())
    }

    pub(super) async fn queue_prompt_after_turn(
        &mut self,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<()> {
        if self.submission_waits_for_attachments() || !self.may_send_message_box(terminal).await? {
            return Ok(());
        }
        // Queued, it would reach the model as text.
        if self.input_ui.shell_mode().is_some() {
            self.notify_status("! commands can't be queued; Enter runs them now");
            return Ok(());
        }
        // Queued, it would reach the session's runtime as a prompt.
        if let Ok(Some(invocation)) = commands::parse_command(self.input_ui.text()) {
            if self.refuse_command(&invocation) {
                return Ok(());
            }
        }
        let prompt = self.expanded_input().trim().to_string();
        let display_prompt = self.input_ui.text().to_string();
        let paste_segments = self.input_ui.paste_segments().to_vec();
        if prompt.is_empty() && self.input_ui.attachment_slots().is_empty() {
            self.clear_submitted_input();
            return Ok(());
        }
        let media = self
            .input_ui
            .take_ready_media()
            .expect("pending attachments block submission");
        let prompt = QueuedPrompt {
            prompt,
            display_prompt,
            paste_segments,
            media,
        };
        self.queue_prompt(prompt, terminal).await
    }

    /// Says why `invocation` cannot run while a turn does; false when it can.
    fn refuse_command_during_turn(&mut self, invocation: &CommandInvocation) -> bool {
        // First, as waiting for the turn's end would not help.
        if self.refuse_command(invocation) {
            return true;
        }
        let command = match invocation.id {
            id if super::daemon_gate::command_route(id)
                == super::daemon_gate::CommandRoute::Prompt =>
            {
                if self.daemon_offers_built_in(id) {
                    return false;
                }
                self.daemon_command_unavailable(&invocation.name);
                return true;
            }
            // A new login is refused: its prompt arrives later and would
            // contend with the turn's approvals for the composer. One under
            // way that an approval hid shows again.
            CommandId::Login if self.daemon_login.is_none() => "login",
            CommandId::Mcp
                if self.daemon_login.is_none()
                    && matches!(
                        super::mcp_actions::McpCommand::parse(&invocation.args),
                        super::mcp_actions::McpCommand::Login(_)
                    ) =>
            {
                "mcp login"
            }
            CommandId::AddDir
            | CommandId::Context
            | CommandId::Hooks
            | CommandId::Logout
            | CommandId::RefreshModels
            | CommandId::Remember
            | CommandId::Rewind
            | CommandId::Tree
            | CommandId::Workflow => &invocation.name,
            CommandId::Login
            | CommandId::Mcp
            | CommandId::New
            | CommandId::Exit
            | CommandId::Theme
            | CommandId::Config
            | CommandId::ChildSessions
            | CommandId::Info
            | CommandId::Help
            | CommandId::Skills
            | CommandId::Agents
            | CommandId::Attach
            | CommandId::Background
            | CommandId::Changelog
            | CommandId::Diff
            | CommandId::Doctor
            | CommandId::Jobs
            | CommandId::Resume
            | CommandId::Sessions
            | CommandId::Triggers
            | CommandId::PullRequest
            | CommandId::Copy
            | CommandId::Export
            | CommandId::Title
            | CommandId::Limits
            | CommandId::Machines
            | CommandId::Spend
            | CommandId::Todo
            | CommandId::Side
            | CommandId::Model
            | CommandId::Advisor
            | CommandId::Codemode
            | CommandId::Permissions
            | CommandId::Fast
            | CommandId::Persistent
            | CommandId::Init
            | CommandId::Compact
            | CommandId::Handoff
            | CommandId::CreateAgent => return false,
        };
        self.set_status(format!(
            "/{command} is unavailable while a model turn is running"
        ));
        true
    }

    pub(super) async fn execute_command_during_turn(
        &mut self,
        invocation: CommandInvocation,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<()> {
        if self.refuse_command_during_turn(&invocation) {
            return Ok(());
        }
        match super::daemon_gate::command_route(invocation.id) {
            super::daemon_gate::CommandRoute::Options => {
                return self.execute_daemon_option_command(&invocation);
            }
            super::daemon_gate::CommandRoute::Prompt => {
                // Raw arguments keep `/agents create`'s sub-action.
                let prompt = format!("/{} {}", invocation.name, invocation.raw_args.trim());
                let prompt = QueuedPrompt {
                    display_prompt: prompt.clone(),
                    prompt,
                    paste_segments: Vec::new(),
                    media: Vec::new(),
                };
                return self.queue_prompt(prompt, terminal).await;
            }
            super::daemon_gate::CommandRoute::Ui => {}
        }
        match invocation.id {
            CommandId::Exit => self.execute_exit_command(),
            CommandId::New => self.execute_new_command(terminal).await,
            CommandId::Resume => self.execute_resume_command(invocation, terminal).await,
            CommandId::Theme => self.open_theme_picker(),
            CommandId::ChildSessions => self.open_child_sessions(),
            CommandId::Config => {
                self.open_daemon_config();
                Ok(())
            }
            CommandId::Info => self.execute_info_command(),
            CommandId::Help => self.execute_help_command(),
            CommandId::Skills => self.execute_skills_command(),
            CommandId::Agents => self.execute_agents_command(),
            CommandId::Attach => self.execute_attach_command(),
            CommandId::Background => self.execute_background_command(),
            CommandId::Changelog => self.execute_changelog_command(&invocation, terminal),
            CommandId::Diff => self.execute_diff_command(),
            CommandId::Doctor => self.start_doctor_command(),
            CommandId::Jobs | CommandId::Sessions => {
                self.open_sessions_view(super::sessions_view::Scope::All);
                Ok(())
            }
            CommandId::Triggers => self.execute_triggers_command(),
            CommandId::PullRequest => self.execute_pull_request_command(&invocation.args),
            CommandId::Copy => self.execute_copy_command(),
            CommandId::Export => self.execute_export_command(&invocation),
            CommandId::Mcp => match super::mcp_actions::McpCommand::parse(&invocation.args) {
                super::mcp_actions::McpCommand::Login(_) => {
                    self.refuse_second_daemon_login();
                    Ok(())
                }
                command => self.execute_mcp_command(command, terminal).await,
            },
            CommandId::Login => {
                self.refuse_second_daemon_login();
                Ok(())
            }
            CommandId::Title => self.execute_title_command(&invocation),
            CommandId::Limits => {
                self.start_limits_command();
                Ok(())
            }
            CommandId::Machines => {
                self.execute_machines_command();
                Ok(())
            }
            CommandId::Spend => self.execute_spend_command(),
            CommandId::Todo => self.execute_todo_command(terminal),
            CommandId::Side => self.execute_side_command(invocation).await,
            CommandId::Model
            | CommandId::Advisor
            | CommandId::CreateAgent
            | CommandId::Codemode
            | CommandId::Permissions
            | CommandId::Init
            | CommandId::Fast
            | CommandId::Persistent
            | CommandId::Compact
            | CommandId::Handoff => {
                unreachable!("option and prompt commands returned above")
            }
            CommandId::AddDir
            | CommandId::Context
            | CommandId::Hooks
            | CommandId::Logout
            | CommandId::RefreshModels
            | CommandId::Remember
            | CommandId::Rewind
            | CommandId::Tree
            | CommandId::Workflow => {
                unreachable!("/{} was refused above", invocation.name)
            }
        }
    }

    pub(super) fn next_running_frame_deadline(
        &self,
        deferred_frame_deadline: Option<Instant>,
    ) -> tokio::time::Instant {
        // Index one slice per frame, but leave a slice between frames: the
        // turn loop polls this sleep before runtime events, so an always-ready
        // deadline would stall the model stream and approvals until indexing
        // finished. Keys are polled first either way.
        if self.measuring_transcript() {
            return tokio::time::Instant::now() + super::older_rows::MEASURE_SLICE;
        }
        let spinner_deadline = Instant::now() + LoadingSpinner::FRAME_INTERVAL;
        let deadline = deferred_frame_deadline.map_or(spinner_deadline, |deferred_deadline| {
            deferred_deadline.min(spinner_deadline)
        });
        let deadline = self
            .streams
            .stream_tick_deadline
            .map_or(deadline, |stream_deadline| stream_deadline.min(deadline));
        let deadline = self
            .input_ui
            .paste_burst()
            .deadline()
            .map_or(deadline, |paste_deadline| paste_deadline.min(deadline));
        tokio::time::Instant::from_std(deadline)
    }

    pub(super) async fn handle_running_terminal_events(
        &mut self,
        first_event: Event,
        terminal: &mut DefaultTerminal,
    ) -> Result<StreamControl, RunningTerminalError> {
        self.observe_questionnaire_input(&first_event);
        self.observe_focus(&first_event);
        self.give_up_wanted(&first_event);
        self.pull_requests.observe(&first_event, Instant::now());
        // Only a resolution caused by this event counts.
        self.turn.take_approval_resolved();
        let mut control = StreamControl::Continue;
        'event: {
            match self.take_exclusive_event(first_event) {
                Ok(resize) => {
                    if resize {
                        self.apply_terminal_resize(terminal)?;
                        self.drain_streams(terminal)?;
                        control = StreamControl::Resize;
                    }
                    if self.should_quit {
                        return Ok(self.request_running_interrupt());
                    }
                    break 'event;
                }
                Err(first_event) => match first_event {
                    Event::Key(key) if key.kind == KeyEventKind::Press => {
                        self.clear_selections();
                        self.clear_rail_pointer_state();
                        if self.settle_request_key(key, Instant::now()) {
                            break 'event;
                        }
                        // Before Esc aborts the turn: like any other key, it
                        // says that one meant for a surface was let go.
                        if self.ignores_stale_press(key, Instant::now()) {
                            break 'event;
                        }
                        if key.code == KeyCode::Esc {
                            match self.running_escape_action() {
                                Some(RunningEscapeAction::CancelInlineShells) => {
                                    let _ = self.cancel_inline_shells();
                                    break 'event;
                                }
                                Some(RunningEscapeAction::ExitShellMode) => {
                                    let _ = self.exit_shell_mode();
                                    break 'event;
                                }
                                Some(RunningEscapeAction::AbortTurn) => {
                                    return Ok(self.request_running_interrupt());
                                }
                                Some(RunningEscapeAction::FocusedComposer) | None => {}
                            }
                        }
                        if self.external_editor_shortcut_matches(key) {
                            self.open_composer_in_editor(terminal)
                                .await
                                .map_err(RunningTerminalError::Terminal)?;
                            // The editor may have replaced the terminal's
                            // status record; restore the active turn's state.
                            self.report_working().await;
                            control = StreamControl::Resize;
                            break 'event;
                        }
                        self.handle_key_during_turn(key, terminal)
                            .await
                            .map_err(|err| {
                                RunningTerminalError::Recoverable(
                                    rho_providers::model::ModelError::InvalidResponse(
                                        err.to_string(),
                                    ),
                                )
                            })?;
                        if self.pending.input_action().is_some() {
                            break 'event;
                        }
                        if self.should_quit {
                            return Ok(self.request_running_interrupt());
                        }
                    }
                    Event::Paste(text) => {
                        self.input_ui.cancel_pointer_click_sequence();
                        self.apply_external_paste(&text);
                    }
                    Event::Resize(_, _) => {
                        self.apply_terminal_resize(terminal)?;
                        self.drain_streams(terminal)?;
                        control = StreamControl::Resize;
                    }
                    Event::Mouse(mouse) => {
                        self.flush_pending_paste_burst();
                        self.input_ui.take_pointer_action();
                        self.handle_mouse_event(mouse.kind, mouse.column, mouse.row, terminal)?;
                        if let Some(action) = self.input_ui.take_pointer_action() {
                            Box::pin(self.run_running_pointer_action(action, terminal))
                                .await
                                .map_err(|err| {
                                    RunningTerminalError::Recoverable(
                                        rho_providers::model::ModelError::InvalidResponse(
                                            err.to_string(),
                                        ),
                                    )
                                })?;
                        }
                    }
                    Event::FocusGained => self.on_focus_gained(),
                    Event::FocusLost => {
                        self.input_ui.cancel_pointer_click_sequence();
                        self.input_ui.finalize_selection();
                        self.settle_side_composer_pointer();
                        self.clear_rail_pointer_state();
                    }
                    _ => {}
                },
            }
        }
        self.flush_due_paste_burst();
        if self.turn.take_approval_resolved() {
            Ok(StreamControl::ApprovalResolved)
        } else {
            Ok(control)
        }
    }

    pub(super) fn running_escape_action(&mut self) -> Option<RunningEscapeAction> {
        if self.running_escape_has_overlay_target() || self.vim_captures_esc() {
            Some(RunningEscapeAction::FocusedComposer)
        } else if !self.pending_inline_shells.is_empty() {
            Some(RunningEscapeAction::CancelInlineShells)
        } else if self.input_ui.shell_mode().is_some() {
            Some(RunningEscapeAction::ExitShellMode)
        } else if self.turn.session_ui().esc_aborts_operation() {
            Some(RunningEscapeAction::AbortTurn)
        } else {
            None
        }
    }

    fn running_escape_has_overlay_target(&mut self) -> bool {
        self.active_palette().is_some()
            || self.pending_input_focused()
            || !matches!(self.input_ui.composer(), ComposerMode::Input)
            // Esc first returns the keyboard from a surface to the composer.
            || self.surfaces.has_keyboard()
    }

    /// Empty-composer abort copy. Overlays, shells, and palettes are already
    /// excluded: this path only paints when the input is empty.
    pub(super) fn composer_shows_abort_hint(&self) -> bool {
        matches!(self.input_ui.composer(), ComposerMode::Input)
            && self.input_ui.shell_mode().is_none()
            && !self.pending_input_focused()
            && !self.vim_captures_esc()
            && !self.surfaces.has_keyboard()
            && self.pending_inline_shells.is_empty()
            && self.turn.session_ui().esc_aborts_operation()
    }

    pub(super) fn request_running_interrupt(&mut self) -> StreamControl {
        if self.turn.tool_calls().is_running() {
            self.set_status("interrupting tool");
        }
        StreamControl::Interrupt
    }
}

#[cfg(test)]
#[path = "during_turn_tests.rs"]
mod tests;
