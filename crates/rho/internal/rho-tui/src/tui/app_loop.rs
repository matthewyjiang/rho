use std::time::{Duration, Instant};

use crate::tui::DefaultTerminal;
use crossterm::event::{Event, KeyEventKind};

use rho_herdr::{HerdrDelivery, HerdrSession};

use super::herdr_resume::HerdrSyncStep;
use super::notifications::Notification;
use super::program_status::{BlockedKind, ProgramStatus};
use super::questionnaire::Attention;
use super::{
    media_attach, ActivityPhase, ActivityStatus, App, BackgroundCounts, ComposerMode, ExitReport,
    HerdrState, PanelOverlay, UserWait,
};

/// What blocks the session on the user, while resting or during a turn.
enum UserBlock<'a> {
    /// An approval, questionnaire, or secret prompt is open.
    Prompt(UserWait),
    /// No provider is usable until the user signs in.
    Auth(&'a str),
}

impl<'a> UserBlock<'a> {
    fn message(&self) -> &'a str {
        match self {
            Self::Prompt(wait) => wait.message(),
            Self::Auth(message) => message,
        }
    }

    fn program_status(&self) -> ProgramStatus {
        match self {
            Self::Prompt(wait) => ProgramStatus::Blocked {
                kind: match wait {
                    UserWait::Approval => BlockedKind::Permission,
                    UserWait::Questionnaire | UserWait::Secret => BlockedKind::Question,
                },
                message: wait.message().to_string(),
            },
            Self::Auth(message) => ProgramStatus::Blocked {
                kind: BlockedKind::Auth,
                message: (*message).to_string(),
            },
        }
    }
}

impl App {
    /// Drop task work for overlays that closed without their close path (for
    /// example an approval replaced the composer), keep the setup screen on
    /// a picker or form, and drain side chat.
    /// Runs in both idle and running loops.
    pub(super) async fn reconcile_overlays(&mut self) -> anyhow::Result<bool> {
        self.cancel_orphaned_doctor_probes().await;
        self.cancel_orphaned_info_refresh().await;
        self.drop_closed_diff_viewer();
        let reopened = self.keep_setup_usable();
        Ok(self.poll_side_chat() || reopened)
    }

    pub(super) fn run<'a>(
        mut self,
        terminal: &'a mut DefaultTerminal,
    ) -> impl std::future::Future<Output = (anyhow::Result<ExitReport>, Vec<u8>)> + 'a {
        // Keep the event-loop future and its construction temporary off the
        // enclosing startup poll frames, which must fit Windows' main stack.
        Box::pin(async move {
            let result = self.run_inner(terminal).await;
            let released = self.release_main_screen(terminal);
            // A loop error explains more than a failed release after it.
            let result = result.and_then(|receipt| released.map(|()| receipt).map_err(Into::into));
            // What takes back this TUI's reports, on success and error alike,
            // for startup's teardown to write last, without retaining App on
            // its stack frame.
            let mut farewell = self.program_status.clear().unwrap_or_default();
            farewell.extend(self.window_title.show(None).unwrap_or_default());
            (result, farewell)
        })
    }

    async fn run_inner(&mut self, terminal: &mut DefaultTerminal) -> anyhow::Result<ExitReport> {
        self.show_taken_daemon_views(terminal).await?;
        self.restore_draft();
        // After the replay the attach already delivered, so the note follows
        // a resumed conversation rather than opening it.
        if let Some(note) = self.info.services.config_upgrade_note.take() {
            self.insert_entry(&super::Entry::Notice(note));
        }
        if let Some(problem) = super::Theme::problem(&self.info.services.settings.theme) {
            self.insert_entry(&super::Entry::Error(problem));
        }
        self.start_catalog_hydrate();
        // A first launch opens the full-screen setup instead of a session.
        // Afterwards the header and statusline carry setup state, so a
        // signed-out session needs no history entry that would scroll away.
        self.start_setup_screen(terminal);
        // Setup that opened keeps the screen: a list inside it would leave
        // it over the session picked.
        let open_sessions_after_draw =
            std::mem::take(&mut self.info.session.open_sessions_at_start)
                && self.setup_step().is_none();
        // The gate needs a free composer; closing the list runs it for the
        // new session, which then stays.
        if !open_sessions_after_draw {
            self.reconcile_auto_classifier_gate()?;
        }
        if self.tool_sources_pending() {
            self.set_status_quiet("loading external tools");
            // Claim the status so `show_daemon_tool_sources_loaded` clears
            // it when loading lands before the first prompt.
            self.status_source = super::StatusSource::ToolSourcesLoading;
        }
        let mut needs_redraw = true;
        let mut first_frame = true;
        while !self.should_quit {
            if let Some(run_id) = self
                .workflow_panel
                .take_watch_request()
                .filter(|_| self.can_open_workflow_watch_from_rail())
            {
                let result = async {
                    let Some(run) = self.load_run_for_watch(run_id.parse()?)? else {
                        return Ok(());
                    };
                    self.open_workflow_watch(run, terminal).await
                }
                .await;
                if let Err(error) = result {
                    self.insert_entry(&super::Entry::Error(format!(
                        "could not watch workflow: {error:#}"
                    )));
                }
                needs_redraw = true;
            }
            let background_ready = self.background_ready();
            needs_redraw |= self.poll_background(terminal, first_frame).await?;
            self.sync_herdr_session().await;
            needs_redraw |= background_ready;
            needs_redraw |= self.update_activity_panels(terminal)?;
            // A subagent may ask while no turn runs.
            needs_redraw |= self.answer_idle_daemon_input(terminal).await?;
            if needs_redraw {
                self.paint(terminal)?;
                needs_redraw = false;
                if first_frame {
                    first_frame = false;
                    if open_sessions_after_draw {
                        self.open_sessions_at_start();
                        // Nothing to pick, so the new session stays.
                        if matches!(self.input_ui.composer(), ComposerMode::Input) {
                            self.start_setup_screen(terminal);
                            self.reconcile_auto_classifier_gate()?;
                        }
                    }
                    // Only skip the first event wait when startup work still
                    // needs a loop-top poll. A blanket continue changed paste
                    // timing on ordinary launches.
                    if open_sessions_after_draw || self.info.session.startup_prompt.is_some() {
                        needs_redraw = true;
                        continue;
                    }
                }
            }
            // The session's turn takes the terminal until the session rests.
            if self.daemon_turn_runs() {
                self.follow_daemon_turn(terminal).await?;
                needs_redraw = true;
                continue;
            }
            let idle_timeout = if self.tasks.has_pending()
                || self.prompt_history.load_pending()
                || self.mcp_argument_completions.is_pending()
                || self.daemon_mcp_offers.is_pending()
                || self.command_refresh.is_pending()
                || self.exclusive.wants_fast_ticks()
                || !self.pending_inline_shells.is_empty()
                || self.history.images().has_pending()
                || self.surfaces.reads_pictures()
                || self.loading_active()
                || self.side_chat_busy()
                || self.input_ui.request_awaits_keys()
            {
                Duration::from_millis(100)
            } else if self.daemon_rail.shows_runs()
                // Lists every session's jobs, which change with no turn here.
                || self.sessions_view_open()
                || self.pull_request_list_open()
                // Its times pass with nothing running.
                || self.background_view_open()
                || self.triggers_view_open()
                || self.process_panel.is_active()
                || self.questionnaire_timeout_running()
            {
                Duration::from_millis(500)
            } else if self.info.services.herdr.is_enabled() {
                super::herdr_resume::HERDR_SYNC_INTERVAL
            } else {
                Duration::from_secs(3600)
            };
            // About to wait for the user: a turn that finished since the
            // last wait notifies now, once per batch of turns, and the
            // terminal hears the resting status at the same moment.
            if let Some(notification) = self.notifier.take_ready() {
                self.send_notification(notification);
            }
            if self.notifier.take_seen(self.exclusive.shows_session()) {
                self.info.session.daemon.mark_seen();
            }
            let resting = self.resting_program_status();
            self.report_program_status(resting);
            let redraw_on_timeout = self.animation_active(Instant::now());
            let timeout = self.event_poll_timeout(idle_timeout);
            let media_attach_pending = !self.media_attach_tasks.is_empty();
            tokio::select! {
                biased;
                event = self.terminal_session.as_mut().expect("terminal session initialized").next_event() => {
                    self.handle_terminal_event(event?, terminal).await?;
                    // Buffered keys change the composer only when the burst flushes.
                    needs_redraw = !self.input_ui.paste_burst().has_pending();
                }
                views = self.info.session.daemon.next_views() => {
                    self.show_daemon_views(views, terminal).await?;
                    needs_redraw = true;
                }
                () = super::panel_overlay::advance(self.input_ui.composer_mut(), &mut self.sessions_leftovers) => {
                    needs_redraw = true;
                }
                outcome = media_attach::next_media_attach_completion(&mut self.media_attach_tasks), if media_attach_pending => {
                    self.finish_media_attach(outcome);
                    needs_redraw = true;
                }
                _ = tokio::time::sleep(timeout) => {
                    needs_redraw |= self.questionnaire_timeout_running();
                    needs_redraw |= self.flush_due_paste_burst();
                    needs_redraw |= redraw_on_timeout;
                }
            }
        }
        self.prompt_history.flush();
        let kept_as_draft = self.finish_drafts().await;
        self.tasks.cancel_all().await;
        self.mcp_argument_completions.cancel();
        Ok(self.exit_report(kept_as_draft))
    }

    fn poll_background<'a>(
        &'a mut self,
        terminal: &'a mut DefaultTerminal,
        first_frame: bool,
    ) -> impl std::future::Future<Output = anyhow::Result<bool>> + 'a {
        // Background work and input dispatch are separate phases. Do not keep
        // background future temporaries on the stack while handling input.
        Box::pin(async move {
            let mut needs_redraw = self.apply_finished_tasks(terminal).await?;
            needs_redraw |= self.release_pending_held_turn(terminal).await?;
            if !first_frame {
                needs_redraw |= self.start_startup_prompt(terminal).await?;
            }
            needs_redraw |= self.poll_prompt_history();
            needs_redraw |= self.reconcile_overlays().await?;
            // The composer decides what to ask about and changes on key events.
            needs_redraw |= self.poll_daemon_mcp_offers().await;
            needs_redraw |= self.poll_command_refresh(terminal).await?;
            needs_redraw |= self.poll_taken().await;
            needs_redraw |= self.poll_mcp_argument_completion().await;
            needs_redraw |= self.poll_markdown_images();
            needs_redraw |= self.poll_surface_pictures();
            let shell_changed = self.finish_completed_inline_shells().await?;
            if !self.is_ui_busy() {
                needs_redraw |= self.start_deferred_info_tree();
            }
            needs_redraw |= shell_changed;
            Ok(needs_redraw)
        })
    }

    pub(super) async fn handle_terminal_event(
        &mut self,
        event: Event,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<()> {
        self.observe_questionnaire_input(&event);
        self.notifier.observe_focus(&event);
        self.give_up_wanted(&event);
        self.end_key_notice(&event);
        self.pull_requests.observe(&event, Instant::now());
        match self.take_exclusive_event(event) {
            Ok(resize) => {
                if resize {
                    self.apply_terminal_resize(terminal)?;
                }
                return Ok(());
            }
            Err(event) => match event {
                Event::Key(key) if key.kind == KeyEventKind::Press => {
                    self.clear_selections();
                    self.agent_rail.clear_pointer_state();
                    self.process_panel.clear_pointer_state();
                    self.workflow_panel.clear_pointer_state();
                    if !self.settle_request_key(key, Instant::now()) {
                        self.handle_key(key, terminal).await?;
                    }
                }
                Event::Paste(text) => {
                    self.input_ui.cancel_pointer_click_sequence();
                    self.apply_external_paste(&text);
                }
                Event::Resize(_, _) => {
                    self.apply_terminal_resize(terminal)?;
                }
                Event::Mouse(mouse) => {
                    self.flush_pending_paste_burst();
                    // Drop an action a running-turn event left behind, so only
                    // this event's pointer can fire one.
                    self.input_ui.take_pointer_action();
                    self.handle_mouse_event(mouse.kind, mouse.column, mouse.row, terminal)?;
                    if let Some(action) = self.input_ui.take_pointer_action() {
                        // Boxed like idle modal keys, so resolver futures stay
                        // out of this event's poll frame.
                        Box::pin(self.run_idle_pointer_action(action, terminal)).await?;
                    }
                }
                Event::FocusGained => self.on_focus_gained(),
                Event::FocusLost => {
                    self.input_ui.cancel_pointer_click_sequence();
                    self.input_ui.finalize_selection();
                    self.settle_side_composer_pointer();
                    self.agent_rail.clear_pointer_state();
                    self.process_panel.clear_pointer_state();
                    self.workflow_panel.clear_pointer_state();
                }
                Event::Key(_) => {}
            },
        }
        Ok(())
    }

    pub(super) fn on_focus_gained(&mut self) {
        self.input_ui.cancel_pointer_click_sequence();
        // Some Windows hosts drop application mouse tracking on focus
        // changes; re-assert so wheel scrolling keeps working.
        if let Some(session) = &self.terminal_session {
            session.reassert_mouse_capture();
        }
        self.refresh_workspace_on_focus();
    }

    pub(super) fn event_poll_timeout(&self, idle_timeout: Duration) -> Duration {
        // Each frame measures one slice of older rows; input still wins the race.
        if self.measuring_transcript() {
            return Duration::ZERO;
        }
        let now = Instant::now();
        let timeout = self.input_ui.paste_burst().poll_timeout(now, idle_timeout);
        let timeout = self
            .pull_request_view_due_in(now)
            .map_or(timeout, |due| due.min(timeout));
        let timeout = self
            .pull_requests_due_in(now)
            .map_or(timeout, |due| due.min(timeout));
        let timeout = self
            .session_calls
            .due_in(self.info.session.daemon.id(), now)
            .map_or(timeout, |due| due.min(timeout));
        let timeout = self
            .history
            .copy_notice()
            .and_then(|notice| notice.visible_until().checked_duration_since(now))
            .map_or(timeout, |remaining| remaining.min(timeout));
        let timeout = self
            .status_overlay
            .as_ref()
            .and_then(|overlay| overlay.visible_until().checked_duration_since(now))
            .map_or(timeout, |remaining| remaining.min(timeout));
        if self.history.scrollbar_hovered() || self.history.scrollbar_drag().is_some() {
            return timeout;
        }
        self.history
            .scrollbar_visible_until()
            .and_then(|visible_until| visible_until.checked_duration_since(now))
            .map_or(timeout, |remaining| remaining.min(timeout))
    }

    pub(super) fn animation_active(&self, now: Instant) -> bool {
        self.loading_active()
            || self.input_ui.request_awaits_keys()
            || self.measuring_transcript()
            || self.exclusive_should_redraw(now)
            || self.agent_rail.is_active()
            || self.process_panel.is_active()
            || self.workflow_panel.is_active()
            || self
                .history
                .copy_notice()
                .is_some_and(|notice| now < notice.visible_until())
            || self
                .status_overlay
                .as_ref()
                .is_some_and(|overlay| overlay.is_visible(now))
            || matches!(
                self.input_ui.composer(),
                ComposerMode::Panel(PanelOverlay::Limits(overlay)) if overlay.is_checking()
            )
            || matches!(
                self.input_ui.composer(),
                ComposerMode::Panel(PanelOverlay::Doctor(overlay)) if overlay.is_checking()
            )
            || matches!(
                self.input_ui.composer(),
                ComposerMode::Panel(PanelOverlay::Spend(overlay)) if overlay.shows_spinner()
            )
            || self.side_chat_busy()
            || self.history.scrollbar_hovered()
            || self.history.scrollbar_drag().is_some()
            || self
                .history
                .scrollbar_visible_until()
                .is_some_and(|until| now < until)
    }

    pub(super) async fn report_herdr_state(&mut self, state: HerdrState, message: Option<&str>) {
        if !self.info.services.herdr.is_enabled() {
            return;
        }
        let (key, session) = self.current_herdr_session();
        self.herdr_sync.note_sent(session.as_ref());
        let delivery = self
            .info
            .services
            .herdr
            .report_state(state, message, session.as_ref())
            .await;
        self.confirm_herdr_claim(key, session.as_ref(), delivery);
    }

    /// Notifies of the open session, unless the daemon says which sessions
    /// call, this one among them (`session_calls.rs`).
    pub(super) fn send_notification(&self, notification: Notification) {
        if !self.session_calls.followed() && self.notifies() {
            self.write_notification(notification, &self.session_name());
        }
    }

    /// Whether this TUI notifies: not when config turned it off, or under
    /// Herdr, which already shows pane state.
    pub(super) fn notifies(&self) -> bool {
        self.info.runtime.notifications && !self.info.services.herdr.is_enabled()
    }

    /// Tells an unfocused terminal of `notification` in the session named
    /// `session`.
    pub(super) fn write_notification(&self, notification: Notification, session: &str) {
        if let Some(bytes) = self.notifier.encode(notification, session) {
            super::notifications::write_to_terminal(&bytes);
        }
    }

    /// Claims the pane before the first frame without delaying it. The report
    /// is built here so its `seq` precedes any report the first frame sends.
    /// Delivery is not awaited: until a claim is confirmed,
    /// [`Self::sync_herdr_session`] keeps claiming.
    pub(super) fn spawn_initial_herdr_report(&mut self) {
        let herdr = self.info.services.herdr.clone();
        if !herdr.is_enabled() {
            return;
        }
        let session = self.herdr_session();
        let message = self.info.services.auth_unavailable.as_deref();
        let state = if message.is_some() {
            HerdrState::Blocked
        } else {
            HerdrState::Idle
        };
        if let Some(report) = herdr.state_report(state, message, session.as_ref()) {
            self.herdr_sync.note_sent(session.as_ref());
            tokio::spawn(async move {
                let _ = herdr.send(report).await;
            });
        }
    }

    /// Brings Herdr in line with the session and the resume command pins:
    /// a new, switched, or dropped session, `/model`, `/permissions`,
    /// reasoning, or a config change from another pane. Runs every loop pass;
    /// a failed report stays pending and is retried on the next pass.
    pub(super) async fn sync_herdr_session(&mut self) {
        if !self.info.services.herdr.is_enabled() {
            return;
        }
        let (key, step) = self.herdr_sync_step();
        let herdr = self.info.services.herdr.clone();
        match step {
            HerdrSyncStep::InSync => {}
            HerdrSyncStep::Claim(session) => self.claim_herdr_pane(key, session).await,
            HerdrSyncStep::Report(session) => {
                self.herdr_sync.note_sent(Some(&session));
                if let HerdrDelivery::Accepted = herdr.report_session(&session).await {
                    self.accept_herdr_key(key);
                }
            }
            HerdrSyncStep::Reclaim(session) => match herdr.release().await {
                HerdrDelivery::Accepted => {
                    self.herdr_sync.note_released();
                    self.claim_herdr_pane(key, session).await;
                }
                HerdrDelivery::Failed => {}
            },
        }
    }

    /// Claims the pane in the current resting state. Herdr takes a resume
    /// command on a claim like this, not on a session update before one.
    async fn claim_herdr_pane(
        &mut self,
        key: super::herdr_resume::HerdrResumeKey,
        session: Option<HerdrSession>,
    ) {
        let (state, message) = self.resting_herdr_state();
        let message = message.map(str::to_string);
        self.herdr_sync.note_sent(session.as_ref());
        let delivery = self
            .info
            .services
            .herdr
            .report_state(state, message.as_deref(), session.as_ref())
            .await;
        self.confirm_herdr_claim(key, session.as_ref(), delivery);
    }

    /// A turn or tool run is in progress.
    pub(super) async fn report_working(&mut self) {
        self.report_program_status(ProgramStatus::Working);
        self.report_herdr_state(HerdrState::Working, None).await;
    }

    /// A prompt now blocks the agent on the user: notify an unfocused
    /// terminal and show the wait in Herdr and the terminal's program status.
    pub(super) async fn wait_for_user(&mut self, wait: UserWait) {
        self.send_notification(Notification::Wait(wait));
        let block = UserBlock::Prompt(wait);
        self.report_program_status(block.program_status());
        self.report_herdr_state(HerdrState::Blocked, Some(block.message()))
            .await;
    }

    /// Reports the resting state to Herdr. The terminal's program status
    /// follows once the event loop waits for input ([`Self::resting_program_status`]).
    pub(super) async fn report_resting_herdr_state(&mut self) {
        let (state, message) = self.resting_herdr_state();
        let message = message.map(str::to_string);
        self.report_herdr_state(state, message.as_deref()).await;
    }

    /// The state Herdr should show while no turn runs.
    fn resting_herdr_state(&self) -> (HerdrState, Option<&str>) {
        match self.resting_wait() {
            Some(wait) => (HerdrState::Blocked, Some(wait.message())),
            None => (HerdrState::Idle, None),
        }
    }

    /// The program status while no turn runs.
    fn resting_program_status(&self) -> ProgramStatus {
        match self.resting_wait() {
            Some(wait) => wait.program_status(),
            // The next message's turn follows at once.
            None if self.pending.queue_runs_on() => ProgramStatus::Working,
            None => self.settled_program_status.clone(),
        }
    }

    fn resting_wait(&self) -> Option<UserBlock<'_>> {
        let prompt = match self.input_ui.request_or_composer() {
            ComposerMode::Approval(_) => Some(UserWait::Approval),
            ComposerMode::Questionnaire(questionnaire) => match questionnaire.attention() {
                Attention::User => Some(UserWait::Questionnaire),
                // The session holding it answers it first: nothing blocks
                // on the user.
                Attention::Session => None,
            },
            ComposerMode::SecretAsk(_) => Some(UserWait::Secret),
            ComposerMode::Input
            | ComposerMode::Picker(_)
            | ComposerMode::Panel(_)
            | ComposerMode::Side
            | ComposerMode::SecretInput(_)
            | ComposerMode::ProxyMonitor(_)
            | ComposerMode::TextInput(_)
            | ComposerMode::TranscriptSearch(_)
            | ComposerMode::Cards(_)
            | ComposerMode::InteractivePending(_)
            | ComposerMode::InlineChoice(_) => None,
        };
        if let Some(prompt) = prompt {
            return Some(UserBlock::Prompt(prompt));
        }
        self.info
            .services
            .auth_unavailable
            .as_deref()
            .map(UserBlock::Auth)
    }

    /// Says again what a program that had the terminal may have changed: the
    /// window's title and, at the next report, the program status.
    pub(super) fn terminal_returned(&mut self) {
        self.program_status.invalidate();
        if let Some(bytes) = self.window_title.show_again() {
            super::notifications::write_to_terminal(&bytes);
        }
    }

    /// Writes a program status report the terminal has not heard yet.
    fn report_program_status(&mut self, status: ProgramStatus) {
        if let Some(bytes) = self.program_status.report(status) {
            super::notifications::write_to_terminal(&bytes);
        }
    }

    pub(super) fn activity_status(&self) -> Option<ActivityStatus> {
        // Keep the activity rail in zen mode. Zen only strips transcript chrome
        // (tools, reasoning, Thinking...); live status still belongs on screen so
        // agent rows are not an orphaned full-width strip.
        let (phase, retry) = match self.input_ui.request_or_composer() {
            // The turn goes on beside one that waits there.
            ComposerMode::Approval(approval) if !approval.waits_beside() => {
                (ActivityPhase::WaitingForApproval, None)
            }
            ComposerMode::Questionnaire(_) | ComposerMode::SecretAsk(_) => {
                (ActivityPhase::WaitingForInput, None)
            }
            _ => {
                let phase = match self.turn.is_queued() {
                    true => ActivityPhase::Queued,
                    false => self.turn.activity_phase(),
                };
                (phase, self.turn.provider_retry_at(Instant::now()))
            }
        };
        ActivityStatus::from_parent_and_background(
            (self.loading_active() && !self.bot_typing())
                .then(|| (phase, retry, self.turn.tool_calls().running_calls())),
            BackgroundCounts {
                agents: self.agent_rail.counts(),
                process_count: self.process_panel.live_count(),
                workflow_count: self.workflow_panel.live_count(),
            },
            self.agent_rail.is_active()
                || self.process_panel.is_active()
                || self.workflow_panel.is_active(),
        )
    }

    pub(super) fn apply_terminal_resize(
        &mut self,
        terminal: &mut DefaultTerminal,
    ) -> std::io::Result<()> {
        self.input_ui.clear_pointer_map();
        match &mut self.scrollback {
            Some(feed) => feed.repaint_after_resize(),
            None => crate::tui::repaint_every_row(terminal)?,
        }
        self.flush_pending_paste_burst();
        self.clamp_overlay_detail_scroll(terminal);
        self.clamp_panel_overlay_scroll(terminal);
        self.clear_selections();
        self.clear_hovered_copy_buttons();
        self.agent_rail.clear_pointer_state();
        self.process_panel.clear_pointer_state();
        self.workflow_panel.clear_pointer_state();
        self.hide_history_scrollbar();
        self.clamp_history_scroll_for_terminal(terminal)
    }

    pub(super) fn update_activity_panels(
        &mut self,
        terminal: &DefaultTerminal,
    ) -> anyhow::Result<bool> {
        // Tick the occupant first so a journal read error cannot leave the
        // panels half-applied.
        let mut changed = self.refresh_exclusive_screen()?;
        // The daemon's jobs and processes feed the rails as they arrive
        // (`daemon_jobs`).
        self.refresh_daemon_rail();
        changed |= self.refresh_background_view(terminal);
        changed |= self.refresh_triggers_view(terminal);
        self.refresh_pull_requests();
        self.tell_session_calls();
        changed |= self.refresh_pull_request_view();
        changed |= self.apply_finished_ui_tasks();
        self.reveal_moved_pull_request(terminal);
        self.restore_tool_sources_hold_activity_if_needed();
        if self.activity_status().is_some() {
            self.turn.start_loading_if_needed();
        }
        Ok(changed)
    }

    pub(super) fn loading_active(&self) -> bool {
        self.is_ui_busy()
            || self.streams.loading_streams_active()
            || matches!(
                self.turn.activity_phase(),
                ActivityPhase::LoadingToolSources
            )
    }

    pub(super) fn reset_usage(&mut self) {
        self.usage.main_cost_usd_micros = None;
        self.usage.extra = Default::default();
        self.usage.daemon_spend = None;
        self.usage.tokens = None;
        self.usage.daemon_cache_warm = None;
    }
}
