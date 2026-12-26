//! Shows a daemon session's [`DaemonView`]s through the TUI's own transcript
//! paths (#1667): history entries and the live tool batch, fed the same
//! view-model events an in-process turn feeds them, and the busy chrome an
//! in-process turn shows, which here follows the job's state. Input
//! requests open and close their prompts through `daemon_answers`.

use std::{sync::Arc, time::Instant};

use super::{
    activity::ActivityPhase,
    bot_talk::Speaker,
    daemon_events::{DaemonView, Moved, Rest, TurnState},
    daemon_failure::failed_turn,
    handoff_display,
    notifications::Notification,
    program_status::ProgramStatus,
    settings_screen::SettingsUpdate,
    tool_card_hover::ToolCardTarget,
    turn_end::TurnEnd,
    App, CardFold, DefaultTerminal, Entry, HerdrState, StatusSource, StreamKind, ToolEntry,
};
use crate::presentation::{
    compaction::compaction_call_id,
    view_model_event::{compact_finished_event, compact_started_event, ViewModelEvent},
};
use rho_protocol::display::Presentation;

/// A turn of the followed daemon session that a `/compact` or `/handoff`
/// prompt started: the turn is the compaction, and shows as one.
#[derive(Default)]
pub(super) struct DaemonCompactTurn {
    /// How its compaction ended, as the status line says it; the turn rests
    /// on it.
    rest_status: Option<&'static str>,
}

impl App {
    /// Applies what the followed daemon session changed.
    pub(super) async fn show_daemon_views(
        &mut self,
        views: Vec<DaemonView>,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<()> {
        for view in views {
            match view {
                DaemonView::Clear => {
                    self.clear_daemon_transcript();
                    self.reset_child_source();
                }
                DaemonView::InputsReset => {
                    self.drop_daemon_inputs();
                    // The replay says one that still stands again.
                    self.suggestion = None;
                }
                DaemonView::User(text) => {
                    self.finish_streams();
                    self.insert_entry(&Entry::User(text));
                }
                DaemonView::BotTalk(talk) => self.show_bot_talk(talk),
                DaemonView::Said(said) if said.by == Speaker::Reaction => {
                    self.insert_reaction(said);
                }
                DaemonView::Said(said) => {
                    self.finish_streams();
                    self.insert_entry(&Entry::Said(said));
                }
                DaemonView::LineCard(card) => {
                    self.finish_streams();
                    self.insert_entry(&Entry::Tool(
                        ToolEntry::new(
                            Presentation::Notification(card),
                            /*expanded*/ false,
                            /*image*/ None,
                            /*started_at*/ None,
                        )
                        .folded(CardFold::Line),
                    ));
                }
                // A `/compact` turn's only text is its reply, which says
                // again what the card shows.
                DaemonView::Text { .. } if self.daemon_compact_turn.is_some() => {}
                // A running turn's text goes through the stream an
                // in-process turn's does, which holds, paces and previews
                // it as `output_streaming` says. History, and a turn this
                // TUI is not showing busy, is written as it stands.
                DaemonView::Text {
                    kind,
                    text,
                    opens,
                    replayed: false,
                } if self.turn.is_provider_turn() => {
                    if opens {
                        // A new message starts a new row, after any notice
                        // held for the last one's end, and from a clean
                        // stream, as each in-process step does.
                        self.finish_streams();
                        self.reset_streams();
                    }
                    self.handle_agent_event(
                        match kind {
                            StreamKind::Assistant => ViewModelEvent::OutputDelta(text),
                            StreamKind::Reasoning => ViewModelEvent::ReasoningDelta(text),
                        },
                        terminal,
                    )?;
                }
                DaemonView::Text {
                    kind,
                    text,
                    opens,
                    replayed: _,
                } => {
                    // Replayed into a running turn, as a reattach's tail
                    // or a reopen mid-reply is: what the stream still holds
                    // came before it, and the turn shows the phase the text
                    // put it in live.
                    let streaming = self.turn.is_provider_turn();
                    if streaming {
                        self.finish_streams();
                        self.turn.set_activity_phase(match kind {
                            StreamKind::Assistant => ActivityPhase::Responding,
                            StreamKind::Reasoning => ActivityPhase::Thinking,
                        });
                    }
                    match (opens, streaming) {
                        (true, true) => {
                            self.reset_streams();
                            self.open_transcript_row(kind.entry(text));
                        }
                        (true, false) => self.open_transcript_row(kind.entry(text)),
                        (false, true) => self.continue_stream_with_replayed(kind, &text),
                        (false, false) => self.push_transcript_entry(kind.entry(text)),
                    }
                }
                DaemonView::ToolRunning { call, kind, card } => {
                    self.turn
                        .tool_calls_mut()
                        .set_kind(call.clone(), kind.into());
                    self.handle_agent_event(
                        ViewModelEvent::ToolStarted {
                            call_id: call,
                            card,
                        },
                        terminal,
                    )?;
                }
                DaemonView::ToolFinished { call, presentation } => {
                    self.handle_agent_event(
                        ViewModelEvent::ToolFinished {
                            call_id: call,
                            presentation,
                            // Images a call returned stay in its wire
                            // content, which cards do not show yet.
                            image_asset: None,
                        },
                        terminal,
                    )?;
                    // Its surface follows its card into the transcript.
                    self.settle_surfaces();
                }
                DaemonView::Surface {
                    call,
                    surface,
                    messages,
                    replayed,
                } => self.show_surface(call, surface, &messages, replayed),
                DaemonView::ReplayEnded => self.finish_surface_replay(),
                DaemonView::CompactionStarted { command } => {
                    if command {
                        self.begin_daemon_compact_turn();
                    }
                    self.handle_agent_event(compact_started_event(), terminal)?;
                    self.set_status("compacting context");
                }
                DaemonView::HandoffStarted { handoff, command } => {
                    if command {
                        self.begin_daemon_compact_turn();
                    }
                    self.handle_agent_event(
                        ViewModelEvent::ToolStarted {
                            call_id: compaction_call_id(),
                            card: handoff_display::running_card(&handoff),
                        },
                        terminal,
                    )?;
                    self.turn.set_activity_phase(ActivityPhase::HandingOff);
                    self.set_status(handoff_display::running_status(&handoff));
                }
                DaemonView::HandoffEnded { end, replayed } => {
                    let status = end.status_label();
                    // The model the session runs on, which a handoff that
                    // did not complete leaves it on.
                    let still_on = self.daemon_options.as_ref().map(|options| {
                        let model = &options.model.current;
                        rho_providers::provider::model_reference(&model.provider, &model.model)
                    });
                    self.handle_agent_event(
                        ViewModelEvent::ToolFinished {
                            call_id: compaction_call_id(),
                            presentation: end.presentation(still_on.as_deref()),
                            image_asset: None,
                        },
                        terminal,
                    )?;
                    if !replayed {
                        self.set_status(status);
                    }
                    if let Some(turn) = &mut self.daemon_compact_turn {
                        turn.rest_status = Some(status);
                    }
                }
                DaemonView::CompactTurnOver => self.daemon_compact_turn = None,
                DaemonView::LaunchSwitch(launch) => self.launch_switch = Some(launch),
                DaemonView::CompactionEnded { outcome, replayed } => {
                    let status = outcome.status_label();
                    self.handle_agent_event(compact_finished_event(outcome), terminal)?;
                    // A replayed one is history: its card says so, and the
                    // status line keeps saying what the session does now.
                    if !replayed {
                        self.set_status(status);
                    }
                    if let Some(turn) = &mut self.daemon_compact_turn {
                        turn.rest_status = Some(status);
                    }
                }
                DaemonView::Plan(list) => {
                    self.set_todo_list(list);
                }
                DaemonView::Context {
                    used_tokens,
                    window_tokens,
                } => {
                    self.handle_agent_event(
                        ViewModelEvent::ContextUsage(
                            rho_sdk::model::ContextUsage::provider_reported(
                                used_tokens,
                                window_tokens,
                            ),
                        ),
                        terminal,
                    )?;
                }
                DaemonView::Spend(cost_usd_micros) => {
                    // The daemon's figure includes the response under way,
                    // so the local estimate of its output starts over.
                    self.usage.live_stream.clear();
                    self.usage.daemon_spend = Some(cost_usd_micros);
                    self.sync_daemon_main_cost();
                }
                DaemonView::Tokens(tokens) => self.usage.tokens = Some(tokens),
                DaemonView::CacheWarm {
                    warming,
                    cost_usd_micros,
                } => self.show_daemon_cache_warm(warming, cost_usd_micros),
                DaemonView::Title(title) => self.daemon_title = Some(title),
                DaemonView::Suggestion(suggestion) => self.suggestion = suggestion,
                DaemonView::PersistentReasoning(enabled) => self.show_persistent_reasoning(enabled),
                DaemonView::Engine(engine) => {
                    self.session_engine = Arc::new(engine);
                    // A replay says the options, which open pages follow, first.
                    self.refresh_open_config_page();
                }
                DaemonView::Options(options) => self.show_daemon_options(*options),
                DaemonView::ChildSessions(update) => self.show_child_sessions(update),
                DaemonView::McpInventory(result) => self.show_daemon_mcp(result),
                DaemonView::McpReloaded(result) => self.show_daemon_mcp_reloaded(result),
                DaemonView::ToolSourcesLoaded => self.show_daemon_tool_sources_loaded(),
                DaemonView::Report { report, result } => self.show_daemon_report(report, result),
                DaemonView::MissingHooks(missing) => self.show_missing_hooks(missing),
                DaemonView::HooksReloaded { refused } => self.show_hooks_reload(refused),
                DaemonView::Login(update) => self.show_daemon_login(update, terminal).await?,
                DaemonView::SubagentAdded(parent) => {
                    if self.info.session.daemon.id() == Some(parent.as_str()) {
                        self.owe_daemon_jobs();
                    }
                }
                DaemonView::DeliveredSteersSaved => {
                    let steers = self.pending.accepted_steering().iter();
                    let delivered = steers.filter(|steer| steer.delivered);
                    let ids: Vec<_> = delivered.map(|steer| steer.id.clone()).collect();
                    self.take_accepted_steering(&ids);
                }
                DaemonView::Jobs(jobs) => {
                    self.show_sessions_view(&jobs);
                    self.show_pull_request_list(&jobs);
                    if let Ok(jobs) = &jobs {
                        self.ask_for_returned_question(jobs).await;
                    }
                    self.show_daemon_jobs(jobs);
                }
                DaemonView::SessionCalls(calls) => self.show_session_calls(calls),
                DaemonView::PullRequests(set) => self.show_daemon_pull_requests(*set),
                DaemonView::Processes { asked, result } => {
                    self.show_daemon_processes(asked, result);
                }
                DaemonView::Background(update) => self.show_background_update(update, terminal),
                DaemonView::SettingsLoaded(Ok(settings)) => {
                    self.show_daemon_settings(SettingsUpdate::Loaded(settings));
                    if self.info.session.daemon.is_draft() {
                        self.read_missing_hooks();
                    }
                }
                DaemonView::SettingsLoaded(Err(error)) => {
                    self.show_daemon_settings(SettingsUpdate::Unreadable(error));
                }
                DaemonView::SettingsChanged(changed) => {
                    self.show_daemon_settings(SettingsUpdate::Changed(changed));
                }
                DaemonView::SettingRefused(error) => self.show_settings_error(error),
                DaemonView::Sync(update) => self.show_sync_update(update),
                DaemonView::ModelsChanged(models) => {
                    self.show_daemon_settings(SettingsUpdate::ModelsChanged(models));
                }
                DaemonView::ConfigureFinished { refused } => {
                    self.finish_daemon_option_request(refused);
                }
                DaemonView::RewindMoved(checkpoint) => {
                    self.preview_rewind_again(checkpoint, Moved::Conversation);
                }
                DaemonView::RewindPreview {
                    checkpoint,
                    asked,
                    answer,
                } => self.show_rewind_preview(checkpoint, asked, answer),
                DaemonView::Turn(state) => self.show_daemon_turn(state).await,
                DaemonView::SteerApplied(id) => {
                    // The user row that follows shows it.
                    let _ = self.take_accepted_steering(std::slice::from_ref(&id));
                }
                DaemonView::SteerDelivered(id) => self.record_delivered_steering(&id),
                DaemonView::InputOpened(request) => {
                    // The reply so far shows above what it asks.
                    self.finish_streams();
                    self.ask_daemon_input(*request).await;
                }
                DaemonView::InputClosed { id, notice } => {
                    self.close_daemon_input(id, notice).await;
                }
                DaemonView::InputHeld(id) => self.daemon_input_held(id),
                DaemonView::InputHolderChanged { id, held_by } => {
                    self.daemon_input_holder_changed(id, held_by).await;
                }
                DaemonView::InputTimeoutStarted { id, deadline_ms } => {
                    self.daemon_input_timeout_started(id, deadline_ms);
                }
                DaemonView::TurnSince(since) if self.turn.is_busy() => {
                    self.turn.start_loading_at(since);
                }
                DaemonView::TurnSince(_) => {}
                DaemonView::PastTurnEnd(past) => {
                    self.finish_streams();
                    self.show_turn_end(past.end, past.took);
                }
                DaemonView::Requesting if self.turn.is_provider_turn() => {
                    self.turn
                        .set_activity_phase(ActivityPhase::WaitingForProvider);
                }
                DaemonView::Requesting => {}
                DaemonView::Retrying(hint) if self.turn.is_provider_turn() => {
                    self.turn
                        .set_activity_phase(ActivityPhase::RetryingProvider);
                    if let Some(hint) = hint {
                        // The attempt's reply is over, so a notice of the
                        // wait shows now rather than after it.
                        self.finish_streams();
                        self.set_status(hint.status_label());
                        self.turn.set_provider_retry(hint, Instant::now());
                    }
                }
                // No turn shows busy to say it retries.
                DaemonView::Retrying(_) => {}
                DaemonView::Status(text) => self.set_status(text),
                DaemonView::Reconnected(text) => self.set_reconnected_status(text),
                // Held until the message under way ends: a
                // notice such as a new title does not break into a reply.
                DaemonView::Notice(text) => self.insert_entry(&Entry::Notice(text)),
                DaemonView::Card(card) => {
                    // A result reaches the model between its messages, so
                    // what the stream still holds was said before it.
                    self.finish_streams();
                    self.daemon_result_delivered(&card);
                    self.insert_entry(&Entry::Tool(ToolEntry::new(
                        Presentation::Notification(card),
                        /*expanded*/ false,
                        /*image*/ None,
                        /*started_at*/ None,
                    )));
                }
                DaemonView::Error(text) => {
                    self.finish_streams();
                    self.insert_entry(&Entry::Error(text));
                }
                DaemonView::SignInFailed(error) => {
                    self.finish_streams();
                    let text = failed_turn(error, &self.info.runtime.provider);
                    self.insert_entry(&Entry::Error(text));
                }
            }
        }
        self.show_launch_switch()
    }

    /// Writes `text`, replayed, as more of the message the running turn's
    /// stream of `kind` shows. It goes through that stream, whole and at
    /// once, so the stream's fence, wrap, and emitted text account for it
    /// when live text continues the message.
    fn continue_stream_with_replayed(&mut self, kind: StreamKind, text: &str) {
        self.streams.stream_mut(kind).push_delta(text);
        if let Some(fragment) = self.streams.stream_mut(kind).finish() {
            self.insert_stream_fragment(fragment, kind);
        }
    }

    /// Appends `entry` as a row of its own, even after a row of its kind
    /// that it would otherwise extend: a new message starts a new row.
    fn open_transcript_row(&mut self, entry: Entry) {
        let index = self.history.len();
        self.history.lines_mut().invalidate_from(index);
        self.history.push(entry);
        self.mark_markdown_images_dirty_from(index);
    }

    /// Shows the session's turn as the job's state says: the busy chrome,
    /// program status, and Herdr state an in-process turn shows while it
    /// runs, and how it ended once it rests.
    pub(super) async fn show_daemon_turn(&mut self, state: TurnState) {
        self.turn.set_queued(state == TurnState::Queued);
        // It follows from the last turn that finished, and an unfollowed
        // session cannot withdraw it.
        if !matches!(state, TurnState::Resting(Rest::Ready, _)) {
            self.suggestion = None;
        }
        match state {
            TurnState::Queued => {
                self.begin_daemon_turn();
                self.report_working().await;
            }
            TurnState::Running => {
                self.begin_daemon_turn();
                if self.turn.activity_phase() == ActivityPhase::WaitingForInput {
                    self.turn.set_activity_phase(ActivityPhase::Starting);
                }
                self.report_working().await;
            }
            TurnState::WaitingForInput => {
                self.begin_daemon_turn();
                self.turn.set_activity_phase(ActivityPhase::WaitingForInput);
                self.report_herdr_state(HerdrState::Blocked, Some("waiting for input"))
                    .await;
            }
            TurnState::Resting(rest, end) => {
                match rest {
                    Rest::Ready | Rest::Interrupted | Rest::Failed { .. } => {
                        self.notifier.session_rested();
                    }
                    Rest::Unfollowed => {}
                }
                self.end_daemon_turn(rest, end).await;
                // The turn may have moved the conversation or written the
                // files an open rewind preview planned against.
                self.refresh_rewind_confirmation();
            }
        }
    }

    /// Starts showing the turn under way as a `/compact`: the card alone,
    /// without the command's row, which the daemon sent just before the
    /// compaction started.
    fn begin_daemon_compact_turn(&mut self) {
        self.daemon_compact_turn = Some(DaemonCompactTurn::default());
        if matches!(self.history.last(), Some(Entry::User(_))) {
            let index = self.history.len() - 1;
            self.history.change_entries(|transcript| {
                transcript.pop();
                Some(index)
            });
            if let Some(start) = self.turn.current_turn_start() {
                self.turn.set_current_turn_start(Some(start.min(index)));
            }
        }
    }

    /// Empties the transcript for a reset replay. A turn that shows busy
    /// keeps its chrome and clock, but its rows are gone: the replay's
    /// running state places its start again, as a first attach does.
    pub(super) fn clear_daemon_transcript(&mut self) {
        // Before the rows go: what the stream held is replayed with them.
        self.reset_streams();
        self.usage.live_stream.clear();
        // A live counter is replayed too, but a restarted daemon that warms
        // nothing never says so.
        self.usage.daemon_cache_warm = None;
        // Token counts are replayed only for a session that has some, which
        // one handed off to another runtime does not.
        self.usage.tokens = None;
        // A session not opened yet, or an older daemon, does not say what
        // runs the session.
        self.session_engine = Arc::default();
        self.show_bot_talk(None);
        self.set_history_entries(Vec::new());
        self.hooks_refusal_shown = None;
        // Told again after the rows, if they are still missing.
        self.missing_hooks.clear();
        self.turn.clear_tool_calls();
        self.clear_surfaces();
        self.set_todo_list(None);
        self.suggestion = None;
        self.drop_daemon_inputs();
        self.turn.set_current_turn_start(None);
        self.turn.reopen_rows();
        self.daemon_compact_turn = None;
        // An approval said to wait went with the rows, so it is told again
        // after them.
        if !std::mem::take(&mut self.told_approvals).is_empty() {
            self.read_sync();
        }
    }

    /// The busy chrome of a turn that started, unless it shows already. A
    /// turn already showing whose rows a reset replay rebuilt starts after
    /// them.
    fn begin_daemon_turn(&mut self) {
        if self.turn.is_provider_turn() {
            if self.turn.current_turn_start().is_none() {
                self.turn.set_current_turn_start(Some(self.history.len()));
            }
            return;
        }
        // After the turn's user row, which the daemon sent first.
        self.turn.set_current_turn_start(Some(self.history.len()));
        // A daemon that restarted may start a turn at once. Any other toast goes,
        // as the turn may end what it says, such as that a message is queued.
        if self.status_source == StatusSource::Reconnected {
            self.set_background_status("running");
        } else {
            self.set_status("running");
        }
        self.begin_provider_turn_ui();
        self.turn.set_activity_phase(ActivityPhase::Starting);
        self.turn.start_loading();
    }

    /// Ends the busy chrome as the turn rested `rest`, with the receipt of
    /// `end`, if it has one, unless the turn was a `/compact`, whose card says it. Cards
    /// still running stay in the transcript as interrupted, as a replay of a
    /// turn the daemon never closed leaves them; a session already at rest
    /// only tidies those.
    ///
    /// Pending work settles as an in-process turn's does: an interrupted
    /// turn hands it back to the composer; any other keeps steers it never
    /// applied as follow-ups, and a completed one, or a `/compact` whose
    /// compaction failed, arms the next follow-up, which the app loop sends
    /// once the composer is free.
    async fn end_daemon_turn(&mut self, rest: Rest, end: Option<TurnEnd>) {
        // What the stream still holds of the reply shows before the turn's
        // closing rows, and nothing of it outlasts the turn.
        self.finish_streams();
        self.reset_streams();
        let compact_turn = self.daemon_compact_turn.take();
        // The daemon withdrew the turn's own requests before it said the
        // turn ended. A prompt still open is a subagent's question, which
        // outlives the turn.
        for (key, entry) in self.turn.interrupted_tool_entries() {
            let kept = ToolCardTarget::Transcript(self.history.len());
            self.card_moved(&key.into(), kept);
            self.insert_entry(&Entry::Tool(entry));
        }
        self.turn.clear_tool_calls();
        self.settle_surfaces();
        // Also those of a session just opened at rest, which no turn showed.
        self.turn.close_rows(self.history.len());
        // However the turn ended, it may have written files its messages named.
        self.history.lines_mut().recheck_missing_paths();
        self.turn.set_activity_phase(ActivityPhase::default());
        if !matches!(rest, Rest::Unfollowed) {
            self.read_missing_hooks();
        }
        if matches!(rest, Rest::Unfollowed) {
            // Nothing will report the end of the warming.
            self.usage.daemon_cache_warm = None;
            // Held for tool sources nothing loads now. Released, they would
            // start the daemon the person stopped.
            if !self.held_turns.is_empty() {
                self.stop_pending_prompts();
            }
        }
        if !self.turn.is_provider_turn() {
            return;
        }
        self.release_surface_answers();
        self.daemon_rail.turn_ended();
        self.daemon_turn_rested_for_info();
        // Read before `stop_loading` clears the turn clock.
        let took = self.turn.elapsed_at(Instant::now());
        if matches!(rest, Rest::Interrupted) {
            self.restore_pending_work_to_input();
        } else {
            self.preserve_unapplied_steering_as_follow_ups();
        }
        self.clear_accepted_steering();
        if let Some(end) = end.filter(|_| compact_turn.is_none()) {
            self.show_turn_end(end, took);
        }
        let (status, settled, notification) = match rest {
            Rest::Ready => {
                self.end_provider_turn_ui();
                let status = if self.pending.has_follow_ups() {
                    self.start_follow_ups = true;
                    format!(
                        "running next queued message ({})",
                        self.pending.follow_up_len()
                    )
                } else {
                    "ready".to_owned()
                };
                (
                    Some(status),
                    ProgramStatus::Done,
                    Some(Notification::TurnFinished),
                )
            }
            Rest::Interrupted => {
                self.end_busy_ui();
                // Said only here, after queued work is back in the composer:
                // a person told sooner could clear or type into it first
                // (#2712).
                (
                    Some("model interrupted".to_owned()),
                    ProgramStatus::Idle,
                    None,
                )
            }
            Rest::Failed { error } => {
                self.end_busy_ui();
                // A failed compaction still sends what waited for it, as a
                // prompt "Compact, then send" parked.
                if compact_turn.is_some() && self.pending.has_follow_ups() {
                    self.start_follow_ups = true;
                }
                (
                    Some("error".to_owned()),
                    ProgramStatus::Error { message: error },
                    Some(Notification::TurnFailed),
                )
            }
            // The error row says why; the turn may run on in the daemon.
            Rest::Unfollowed => {
                self.end_busy_ui();
                (None, ProgramStatus::Idle, None)
            }
        };
        self.turn.stop_loading();
        self.unsent_command = None;
        self.turn.set_current_turn_start(None);
        // A `/compact` turn rests as its compaction ended.
        let compaction_status = compact_turn
            .and_then(|turn| turn.rest_status)
            .map(str::to_owned);
        // A change made during the turn keeps its notice past `ready`.
        if let Some(status) = compaction_status.or(status) {
            self.set_background_status(status);
        }
        self.settled_program_status = settled;
        self.notifier.turn_ended(notification);
        self.report_resting_herdr_state().await;
    }
}

#[cfg(test)]
#[path = "daemon_transcript_tests.rs"]
mod tests;
