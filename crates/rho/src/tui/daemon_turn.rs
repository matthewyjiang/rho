//! Runs a daemon session's turns from the TUI (#1667): sends composer
//! prompts, follows the turn while it runs, and cancels or steers it.
//!
//! The daemon owns the turn. A prompt only asks it to start one: the user
//! row is the daemon's `user_message` echo, and the busy chrome follows the
//! job's state ([`super::daemon_transcript`]). While the job runs, or waits
//! for input, the app loop hands the terminal to [`App::follow_daemon_turn`],
//! which routes keys through `during_turn`, so Esc cancels, Enter queues a
//! steer, which this sends to the daemon, and an open input request's prompt
//! takes its keys (`daemon_answers`). Quitting leaves the turn running in the
//! daemon, which keeps the session.

use std::time::Instant;

use rho_protocol::{PromptAuthor, TurnErrorKind, TurnOutcome};

use super::{
    daemon_failure::DaemonFailure,
    daemon_prompt,
    daemon_session::CameBack,
    drafts,
    during_turn::RunningTerminalError,
    pending_input::{AcceptedSteering, PendingInputAction},
    App, ChatMedia, DefaultTerminal, Entry, FrameScheduler, PasteSegment, StreamControl,
    TurnPrompt,
};

impl App {
    /// Whether the followed daemon session runs a turn.
    pub(super) fn daemon_turn_runs(&self) -> bool {
        self.turn.is_provider_turn()
    }

    /// Sends `turn` with `media` to the daemon session as
    /// [`Self::send_daemon_turn`] does: every prompt that starts a model
    /// request goes through here.
    ///
    /// The daemon starts a turn only once the session's MCP servers
    /// connected, and the TUI would wait for it meanwhile, so every path to
    /// [`Self::send_daemon_turn`] holds the turn here until they have.
    pub(super) async fn submit_daemon_turn(
        &mut self,
        turn: TurnPrompt,
        media: Vec<ChatMedia>,
        paste_segments: Vec<PasteSegment>,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<()> {
        if !self
            .ensure_promptable_daemon_session("could not send the prompt", terminal)
            .await?
        {
            self.give_back_turn(turn, media, paste_segments);
            return Ok(());
        }
        if self.daemon_tool_sources_loading() {
            self.hold_turn(turn, media, paste_segments);
            return Ok(());
        }
        self.send_daemon_turn(turn, media, paste_segments, terminal)
            .await
    }

    /// Puts a turn that was not sent back in the composer, above what was
    /// typed or came back there since.
    pub(super) fn give_back_turn(
        &mut self,
        turn: TurnPrompt,
        media: Vec<ChatMedia>,
        paste_segments: Vec<PasteSegment>,
    ) {
        self.show_draft(drafts::unsent(&turn.display, &paste_segments, &media));
    }

    pub(super) fn daemon_tool_sources_loading(&self) -> bool {
        self.info.session.daemon.tool_sources_loading()
    }

    /// Has the daemon hold the session, ahead of a prompt or a command that
    /// reads it: opens the new session a first prompt opens, with the
    /// settings chosen before it, and attaches one whose daemon stopped
    /// again, starting a daemon when none runs. Ahead of the hold for its MCP
    /// servers, which only an open session connects. `None` when it could not
    /// open, which the transcript says; the caller gives a prompt back.
    pub(super) async fn ensure_daemon_session(
        &mut self,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<Option<CameBack>> {
        let daemon = &mut self.info.session.daemon;
        let (opened, failure) = if daemon.is_draft() {
            let opened = daemon.open_drafted().await;
            (
                opened.map(|()| CameBack::AsItWas),
                "could not open the session",
            )
        } else {
            (daemon.reopen().await, "could not reopen the session")
        };
        self.show_taken_daemon_views(terminal).await?;
        if let Err(error) = &opened {
            self.insert_entry(&Entry::Error(format!("{failure}: {error:#}")));
        }
        Ok(opened.ok())
    }

    /// As [`Self::ensure_daemon_session`], for a prompt: `false`, which the
    /// transcript says too, `failure` first, also when the session came back
    /// without the conversation, or with other persistent reasoning than the
    /// person sent it to, so it must not run unseen.
    pub(super) async fn ensure_promptable_daemon_session(
        &mut self,
        failure: &str,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<bool> {
        let persistent = self.prompt_mode().expects_persistent();
        let changed = match self.ensure_daemon_session(terminal).await? {
            None => return Ok(false),
            Some(CameBack::WithoutConversation) => "the session's conversation was not saved",
            // A toggle the daemon has yet to confirm counts on both sides;
            // the prompt waits for it as it is sent.
            Some(CameBack::AsItWas) if self.prompt_mode().expects_persistent() != persistent => {
                "persistent reasoning changed"
            }
            Some(CameBack::AsItWas) => return Ok(true),
        };
        self.insert_entry(&Entry::Error(format!("{failure}: {changed}")));
        Ok(false)
    }

    /// Asks the daemon to run `turn` with `media` now: the caller already
    /// held it while the session's MCP servers connected. On a refusal the
    /// transcript says why and the composer gets the prompt back, so the
    /// caller clears the composer before calling. A turn that ended before
    /// it saved its prompt is not a refusal: the daemon's own rows say how
    /// it ended, so the prompt comes back without another. A command the
    /// daemon refused, as `/init` in plan mode, does not come back either:
    /// it goes to the input history as a sent one does.
    pub(super) async fn send_daemon_turn(
        &mut self,
        turn: TurnPrompt,
        media: Vec<ChatMedia>,
        paste_segments: Vec<PasteSegment>,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<()> {
        // Else what is typed until the answer would land in a refused prompt.
        let mut terminal_session = self.terminal_session.take();
        let request = self.request_daemon_turn(&turn, &media);
        let answer = match &mut terminal_session {
            Some(session) => session.hold_input_during(request).await,
            None => request.await,
        };
        self.terminal_session = terminal_session;
        if let Err(error) = answer {
            // Why the prompt found no attachment, such as a failed reattach
            // after a daemon restart, shows first.
            self.show_taken_daemon_views(terminal).await?;
            let ended = error
                .downcast_ref::<DaemonFailure>()
                .and_then(DaemonFailure::turn_ended);
            match ended {
                // The daemon refused the command itself, and its row says
                // why: sent, as far as the composer goes.
                Some(TurnOutcome::Failed { error })
                    if error.kind == TurnErrorKind::Configuration =>
                {
                    if !turn.history.is_empty() {
                        self.push_input_history(&turn.history);
                    }
                    self.reset_input_history_navigation();
                    return Ok(());
                }
                // The daemon's rows say how the turn ended.
                Some(
                    TurnOutcome::Failed { .. }
                    | TurnOutcome::Cancelled
                    | TurnOutcome::TimedOut { .. },
                ) => {}
                // Not sent, or ended in a way this rho cannot show.
                Some(_) | None => self.insert_entry(&Entry::Error(format!(
                    "could not send the prompt: {error:#}"
                ))),
            }
            self.drafts
                .returning
                .push(drafts::unsent(&turn.display, &paste_segments, &media));
            return Ok(());
        }
        if !turn.history.is_empty() {
            self.push_input_history(&turn.history);
        }
        self.reset_input_history_navigation();
        self.show_taken_daemon_views(terminal).await
    }

    /// Sends the next queued follow-up once a turn completed armed
    /// `start_follow_ups` and the composer is free. Reports whether anything
    /// changed.
    pub(super) async fn start_next_follow_up(
        &mut self,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<bool> {
        // Another client's turn may run meanwhile; its end arms this again.
        if !self.start_follow_ups
            || self.input_ui.composer().blocks_held_turn_start()
            || self.is_ui_busy()
        {
            return Ok(false);
        }
        self.start_follow_ups = false;
        let Some(prompt) = self.pending.pop_follow_up() else {
            return Ok(false);
        };
        self.pending_input_changed();
        self.select_pending_recall_target();
        let turn = TurnPrompt::standard(prompt.prompt.clone(), prompt.display_prompt.clone());
        let mut content = daemon_prompt::prompt_content(&turn, &prompt.media);
        // A queued message is attended for hook checks, but is not a direct
        // prompt. Context excludes a proposal regardless of what it says.
        if crate::paths::rho_dir().ok().is_none_or(|home| {
            matches!(
                crate::paths::bot_place(self.info.session.daemon.workspace(), &home),
                Some(crate::paths::BotPlace::Chat)
            )
        }) {
            content.push(rho_protocol::ContentBlock::Context {
                text: "Queued follow-up. Reply in private only.".into(),
            });
        }
        if let Err(error) = self
            .send_prompt_content(content, PromptAuthor::Person)
            .await
        {
            self.show_taken_daemon_views(terminal).await?;
            self.pending.push_follow_up_front(prompt);
            self.pending_input_changed();
            self.insert_entry(&Entry::Error(format!(
                "could not send the queued message: {error:#}"
            )));
            return Ok(true);
        }
        self.show_taken_daemon_views(terminal).await?;
        Ok(true)
    }

    /// Starts a daemon turn of `turn` with `media`. Once this returns, what
    /// the daemon sent before it answered, such as the turn's start, waits
    /// for [`Self::show_taken_daemon_views`], as does, on an error, what
    /// ended the attachment, such as a failed reattach.
    pub(super) async fn request_daemon_turn(
        &mut self,
        turn: &TurnPrompt,
        media: &[ChatMedia],
    ) -> anyhow::Result<()> {
        self.request_daemon_prompt(turn, media, PromptAuthor::Person)
            .await
    }

    /// [`Self::request_daemon_turn`] for a prompt `author` sends: the
    /// daemon keeps no user message for one the TUI sends on the person's
    /// behalf, as the workflow hub's start.
    pub(super) async fn request_daemon_prompt(
        &mut self,
        turn: &TurnPrompt,
        media: &[ChatMedia],
        author: PromptAuthor,
    ) -> anyhow::Result<()> {
        self.send_prompt_content(daemon_prompt::prompt_content(turn, media), author)
            .await
    }

    async fn send_prompt_content(
        &mut self,
        content: Vec<rho_protocol::ContentBlock>,
        author: PromptAuthor,
    ) -> anyhow::Result<()> {
        // The person moved on from a report still on its way.
        self.awaited_daemon_report = None;
        let mode = self.prompt_mode();
        self.info.session.daemon.prompt(content, author, mode).await
    }

    /// Shows what the daemon sent up to now without waiting, so a turn the
    /// TUI just started shows busy before the next key is read.
    pub(super) async fn show_taken_daemon_views(
        &mut self,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<()> {
        let views = self.info.session.daemon.take_views();
        self.show_daemon_views(views, terminal).await
    }

    /// Follows the daemon session's running turn until it rests, or the
    /// person quits: Esc cancels it, and Enter steers it.
    pub(super) async fn follow_daemon_turn(
        &mut self,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<()> {
        let mut frame_scheduler = FrameScheduler::new(Instant::now());
        self.draw_running_frame(terminal, &mut frame_scheduler)?;
        while self.daemon_turn_runs() && !self.should_quit {
            let mut needs_redraw = self.update_activity_panels(terminal)?;
            needs_redraw |= self.reconcile_overlays().await?;
            needs_redraw |= self.show_returned_prompts();
            needs_redraw |= self.poll_surface_pictures();
            needs_redraw |= self.finish_completed_inline_shells().await?;
            needs_redraw |= self.poll_command_refresh(terminal).await?;
            if needs_redraw {
                self.draw_running_frame(terminal, &mut frame_scheduler)?;
            }
            let frame_deadline =
                self.next_running_frame_deadline(frame_scheduler.deferred_deadline());
            let media_attach_pending = !self.media_attach_tasks.is_empty();
            tokio::select! {
                biased;
                event = self.terminal_session.as_mut().expect("terminal session initialized").next_event() => {
                    let control = self
                        .handle_running_terminal_events(event?, terminal)
                        .await;
                    self.answer_daemon_input(terminal).await?;
                    match control {
                        // Quitting leaves the turn to the daemon, unless
                        // nothing could follow it again: a session with no
                        // file cannot be resumed, so its turn ends here.
                        Ok(StreamControl::Interrupt)
                            if self.should_quit && !self.info.session.no_save => {}
                        Ok(StreamControl::Interrupt) => self.cancel_daemon_turn().await,
                        Ok(
                            StreamControl::Continue
                            | StreamControl::Resize
                            | StreamControl::ApprovalResolved,
                        ) => {}
                        Err(RunningTerminalError::Recoverable(error)) => {
                            self.insert_entry(&Entry::Error(format!(
                                "could not handle input: {error}"
                            )));
                        }
                        Err(RunningTerminalError::Terminal(error)) => return Err(error),
                    }
                    self.send_daemon_pending_input().await;
                    self.pending_input_changed();
                    self.draw_running_frame(terminal, &mut frame_scheduler)?;
                }
                views = self.info.session.daemon.next_views() => {
                    self.show_daemon_views(views, terminal).await?;
                    if frame_scheduler.request_background_frame(Instant::now()) {
                        self.draw_running_frame(terminal, &mut frame_scheduler)?;
                    }
                }
                () = super::panel_overlay::advance(self.input_ui.composer_mut(), &mut self.sessions_leftovers) => {
                    self.draw_running_frame(terminal, &mut frame_scheduler)?;
                }
                // An attachment pasted during the turn, which a steer carries.
                outcome = super::media_attach::next_media_attach_completion(&mut self.media_attach_tasks), if media_attach_pending => {
                    self.finish_media_attach(outcome);
                    self.draw_running_frame(terminal, &mut frame_scheduler)?;
                }
                _ = tokio::time::sleep_until(frame_deadline) => {
                    self.drain_stream_tick(terminal)?;
                    self.flush_due_paste_burst();
                    self.draw_running_frame(terminal, &mut frame_scheduler)?;
                }
            }
        }
        Ok(())
    }

    pub(super) fn draw_running_frame(
        &mut self,
        terminal: &mut DefaultTerminal,
        frame_scheduler: &mut FrameScheduler,
    ) -> anyhow::Result<()> {
        self.paint(terminal)?;
        frame_scheduler.rendered(Instant::now());
        Ok(())
    }

    /// Asks the daemon to stop its turn; the turn's end shows that it did.
    pub(super) async fn cancel_daemon_turn(&mut self) {
        if let Err(error) = self.info.session.daemon.cancel().await {
            self.insert_entry(&Entry::Error(format!(
                "could not cancel the turn: {error:#}"
            )));
        }
    }

    /// Sends what the pending panel asked for since: a steer to withdraw,
    /// then the steers queued meanwhile. A steer the daemon refuses, and
    /// every one queued after it, becomes a follow-up.
    async fn send_daemon_pending_input(&mut self) {
        if let Some(action) = self.pending.take_input_action() {
            let id = match &action {
                PendingInputAction::EditAccepted { id, .. }
                | PendingInputAction::DiscardAccepted { id } => id.clone(),
            };
            let retraction = match self.info.session.daemon.unsteer(&id).await {
                Ok(outcome) => steering_retraction(outcome),
                Err(error) => Err(format!("{error:#}")),
            };
            self.finish_steering_retraction(action, retraction);
        }
        while let Some(prompt) = self.pending.steering_prompts_mut().pop_front() {
            match self
                .info
                .session
                .daemon
                .steer(prompt.prompt.clone(), &prompt.media)
                .await
            {
                Ok(id) => {
                    self.pending
                        .accepted_steering_mut()
                        .push_back(AcceptedSteering {
                            id,
                            prompt,
                            delivered: false,
                        });
                    self.select_pending_recall_target();
                }
                Err(error) => {
                    let unsent: Vec<_> = std::iter::once(prompt)
                        .chain(self.pending.steering_prompts_mut().drain(..))
                        .collect();
                    for prompt in unsent.into_iter().rev() {
                        self.pending.push_follow_up_front(prompt);
                    }
                    self.select_pending_recall_target();
                    self.notify_status(format!("steer queued as follow-up: {error:#}"));
                    return;
                }
            }
        }
    }
}

/// What withdrawing a steer did, as the pending panel shows it.
fn steering_retraction(
    outcome: rho_protocol::UnsteerOutcome,
) -> Result<rho_sdk::SteeringRetraction, String> {
    match outcome {
        rho_protocol::UnsteerOutcome::Withdrawn => Ok(rho_sdk::SteeringRetraction::Retracted),
        rho_protocol::UnsteerOutcome::Delivered => Ok(rho_sdk::SteeringRetraction::Delivered),
        rho_protocol::UnsteerOutcome::Applied => Ok(rho_sdk::SteeringRetraction::AlreadyApplied),
        rho_protocol::UnsteerOutcome::NotFound => Ok(rho_sdk::SteeringRetraction::NotFound),
        // `Unknown`, or an outcome a newer daemon sends.
        _ => Err("the rho daemon answered with an outcome this client does not know".into()),
    }
}
