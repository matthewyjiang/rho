//! A daemon session's events as the transcript changes the TUI shows (#1667).
//!
//! [`DaemonEvents`] reads one session's [`SessionEvent`]s, replayed or live,
//! and says what each changes as [`DaemonView`]s, which `daemon_transcript`
//! applies through the TUI's own transcript paths: history entries for
//! messages, notices, and finished tool cards, and the live tool batch for
//! cards still running. The daemon draws each tool card with the shared
//! presenter (`ToolCallUpdate::display`).
//!
//! The job's state says whether a turn runs ([`TurnState`]), which drives
//! the TUI's busy chrome; steers carry their id, so the TUI's pending panel
//! drops a steer once the daemon applied it. A reset's replayed state is history:
//! the attach says which turn the replay ends in, by id, and only that
//! turn, while under way, shows busy before the replay is over, so the TUI
//! never times or announces a turn it only read back (#1777).
//!
//! Input requests open and close through [`OpenInputs`], which keeps those
//! still open, so the ones a replay leaves open show once it ends
//! ([`DaemonEvents::end_replay`]).
//!
//! Otherwise it holds only what the events leave implicit: which message the
//! last text chunk extended, the reply the last turn streamed, each open
//! call's last card, which a call cut off shows as interrupted, and why a
//! turn failed, which its job state leaves out.

use std::{
    path::Path,
    time::{Duration, Instant},
};

use rho_protocol::{
    display::{Presentation, ToolCard},
    InputRequest, InputRequestId, JobState, LoginId, LoginOutcome, LoginPrompt, MessageId,
    MessageOrigin, Replay, SessionEvent, SessionId, SessionQueue, SteerId, ToolCallUpdate,
    ToolContent, ToolKind, TurnId, TurnOutcome,
};
use rho_sdk::ToolCallId;

mod open_cards;
mod shown_turn;

use open_cards::OpenCards;
use shown_turn::ShownTurn;

use super::{
    activity::ProviderRetryHint,
    bot_talk::{from_discord, told, BotTalk, Said},
    daemon_background::BackgroundUpdate,
    daemon_compaction::DaemonCompactions,
    daemon_content::{card_text, todo_list, user_text},
    daemon_inputs::{AnswerRefusal, OpenInputs},
    handoff_display::HandoffUiEnd,
    handoff_need::HandoffNeed,
    model_switch::LaunchSwitch,
    sent_message::user_view,
    turn_end::{PastTurn, TurnEnd, TurnEnds},
    StreamKind,
};
use rho_sessions::presentation::compaction::CompactionUiOutcome;
use rho_sessions::{
    app::streamed_reply::{MissingReply, StreamedReply},
    cache_warm::WarmProgress,
    commands::SessionEngine,
    tools::todo::TodoList,
};

/// Why the TUI asked the daemon for a rewind preview, which decides what
/// its answer tells the person.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::tui) enum PreviewAsked {
    /// The person picked the checkpoint, from `/rewind`'s list or by id.
    Picked,
    /// The confirmation on screen went stale, as `Moved` says.
    Again(Moved),
}

/// What made a rewind confirmation on screen stale.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::tui) enum Moved {
    /// The session came to rest while it was open: a turn ended, or a
    /// reattach replayed the conversation.
    Session,
    /// The daemon refused its rewind: the conversation moved on since its
    /// preview.
    Conversation,
}

/// One change to what the TUI shows of a daemon session.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum DaemonView {
    /// Saved rows only, above the start of the current document.
    History {
        page: Result<Vec<DaemonView>, String>,
        intent: Option<super::daemon_session::Load>,
    },
    /// Drop the transcript, live cards, and checklist: a reset replay
    /// starts the session over.
    Clear,
    /// Drop input prompts before rebuilding them from a tail replay.
    InputsReset,
    /// A user message the person wrote, as the transcript shows it.
    User(String),
    About(String, Box<rho_protocol::PromptAbout>),
    /// A card that shows as its title until opened: a user message another
    /// session sent or rho wrote ([`super::sent_message`]), or a card
    /// that fits its title ([`Self::on_one_line`]).
    LineCard(Box<rho_protocol::display::NotificationCard>),
    /// The session is this talk with the bot, or none.
    BotTalk(Option<rho_bot::SavedTalk>),
    Said(Said),
    /// More of the agent's reply or reasoning. `opens` starts a new
    /// transcript row, as a new message does, instead of extending the last.
    /// `replayed` text was said before this TUI followed: history, to
    /// write as it stands rather than stream.
    Text {
        kind: StreamKind,
        text: String,
        opens: bool,
        replayed: bool,
    },
    /// A tool call's running card, opened or replaced.
    ToolRunning {
        call: ToolCallId,
        kind: ToolKind,
        card: ToolCard,
    },
    /// A tool call closed with this presentation.
    ToolFinished {
        call: ToolCallId,
        presentation: Presentation,
    },
    /// The A2UI surface a `ui` call carries, after the card it is drawn
    /// under. Every update of the call repeats it. `replayed` when the
    /// call showed it before this TUI followed.
    Surface {
        call: ToolCallId,
        surface: String,
        messages: Vec<serde_json::Value>,
        replayed: bool,
    },
    /// The replay of an attach is over: what follows is live, but for the
    /// turn and the requests it ended with.
    ReplayEnded,
    /// The session's pull requests changed: all of them.
    PullRequests(Box<rho_protocol::SessionPullRequests>),
    /// A compaction started: its card opens. `command` when a `/compact`
    /// prompt started it, so the turn is the compaction.
    CompactionStarted {
        command: bool,
    },
    /// The compaction under way ended: its card closes, and the status
    /// line says how. `replayed` when an attach's replay reads it back,
    /// as it reads back each compaction of saved history: only its card
    /// shows, and the status line is left alone.
    CompactionEnded {
        outcome: CompactionUiOutcome,
        replayed: bool,
    },
    /// A handoff started: its card opens, naming where the session goes.
    /// `command` when a `/handoff` prompt started it, so the turn is the
    /// handoff, as a `/compact` turn is its compaction.
    HandoffStarted {
        handoff: Box<rho_protocol::ContextHandoff>,
        command: bool,
    },
    /// The handoff under way ended as `end` says, `replayed` as a
    /// compaction's end is.
    HandoffEnded {
        end: HandoffUiEnd,
        replayed: bool,
    },
    /// The turn a `/compact` prompt started is over, live or replayed:
    /// what follows shows as any turn's does.
    CompactTurnOver,
    /// The turn that just rested did so because this terminal stopped it.
    StoppedHere,
    /// The launch asked for another model than a saved session runs, which
    /// the TUI switches to, asking first when that hands conversation off.
    LaunchSwitch(LaunchSwitch),
    /// The session's checklist, replacing the last; `None` while it has none.
    Plan(Option<TodoList>),
    /// How full the model's context is.
    Context {
        used_tokens: u64,
        window_tokens: Option<u64>,
    },
    /// The daemon's cumulative session spend, independent of context tokens.
    Spend(Option<u64>),
    /// The tokens the session has used, over the same requests.
    Tokens(rho_protocol::TokenUsage),
    /// The host's keep-warm: its ping counter while it warms the prompt
    /// cache, and what its pings have cost since the daemon loaded the
    /// session, which [`Self::Spend`] counts too.
    CacheWarm {
        warming: Option<WarmProgress>,
        cost_usd_micros: u64,
    },
    Title(String),
    /// The suggested next message, or `None` once it is withdrawn.
    Suggestion(Option<String>),
    Options(Box<rho_protocol::SessionOptions>),
    ChildSessions(super::child_sessions::Update),
    Extensions(Box<super::extensions::Update>),
    PersistentReasoning(Option<bool>),
    /// What runs the session's turns, and what it cannot do.
    Engine(SessionEngine),
    /// On-demand inventory response; ignored if the person closed the picker.
    McpInventory(Result<Box<super::mcp_marks::McpServers>, String>),
    /// A change of an MCP server's marks ended: why it was not saved, if it
    /// was not, and the servers read after it.
    McpMarked {
        /// Counts the mark as unsaved until this is dropped.
        unsaved: super::daemon_requests::Unanswered,
        refused: Option<String>,
        servers: Result<Box<super::mcp_marks::McpServers>, String>,
    },
    /// What `/mcp reload` did, with the inventory afterwards.
    McpReloaded(Result<super::mcp_marks::McpReloaded, String>),
    /// The session's MCP servers stopped connecting, so a held prompt may
    /// go.
    ToolSourcesLoaded,
    /// A report the person asked for, as the daemon presents it.
    Report {
        report: rho_protocol::SessionReport,
        result: Result<serde_json::Value, super::daemon_reports::ReportRefusal>,
    },
    /// The hooks the session runs without, all of them.
    MissingHooks(Vec<rho_sessions::hooks::MissingHookView>),
    /// The daemon answered `/hooks`' reload: `refused` says why the session
    /// keeps the hooks it had. The hooks report follows.
    HooksReloaded {
        refused: Option<String>,
    },
    /// What the interactive login the TUI started in the daemon did.
    Login(LoginUpdate),
    /// A push added a subagent to this session's followed job list.
    SubagentAdded(SessionId),
    /// The daemon's jobs, asked for to refresh the rails.
    Jobs(Result<Vec<rho_protocol::JobSummary>, String>),
    /// The sessions that call the person; `None` once nothing follows the
    /// jobs that say so.
    SessionCalls(Option<Vec<super::session_states::Calling>>),
    /// The session's processes, asked for to refresh the process rail, and
    /// the output `asked` for the peek view.
    Processes {
        asked: Option<rho_protocol::ProcessOutputParams>,
        result: Result<rho_protocol::SessionProcessesResponse, String>,
    },
    /// The session's background work, for `/background`.
    Background(BackgroundUpdate),
    /// The messages that wait in the session's queue, all of them.
    Queue(SessionQueue),
    /// The daemon's settings, read once the session attached and again on
    /// each reconnect, or why they could not be read.
    SettingsLoaded(Result<Box<super::daemon_settings::DaemonSettings>, String>),
    /// Settings of a namespace the TUI read changed.
    SettingsChanged(Box<rho_protocol::ConfigChangedParams>),
    /// A settings write of this TUI's did not save, and why.
    SettingRefused(String),
    /// What this machine syncs with others.
    Sync(super::sync_state::SyncUpdate),
    /// The models the settings' model pages offer changed.
    ModelsChanged(Box<rho_protocol::ModelList>),
    /// One background configure request finished, successfully or otherwise.
    ConfigureFinished {
        refused: bool,
    },
    /// The daemon refused this TUI's rewind of the checkpoint because the
    /// conversation moved on since its preview: it previews again.
    RewindMoved(rho_protocol::TreeNodeId),
    /// The daemon's preview of the rewind of `checkpoint`, asked for as
    /// `asked` says, or why it could not preview it.
    RewindPreview {
        checkpoint: rho_protocol::TreeNodeId,
        asked: PreviewAsked,
        answer: Result<Box<rho_protocol::SessionRewindPreviewResponse>, String>,
    },
    /// Whether a turn runs, as the job's state says.
    Turn(TurnState),
    /// The turn read the message the queue lists as this turn: the user row
    /// that follows shows it.
    SteerApplied(TurnId),
    /// The provider took that message mid-request; it can no longer be taken
    /// back.
    SteerDelivered(TurnId),
    /// An input request to put to the person: opened live, or still open
    /// when the replay ended.
    InputOpened(Box<InputRequest>),
    /// Input request `id` closed without the TUI's answer; `notice` says
    /// how.
    InputClosed {
        id: InputRequestId,
        notice: String,
    },
    /// Input request `id` no longer times out: a client held it.
    InputHeld(InputRequestId),
    /// Question `id` moved to `held_by`, the session that may answer it
    /// now, or, `None`, to the person.
    InputHolderChanged {
        id: InputRequestId,
        held_by: Option<SessionId>,
    },
    /// Input request `id`'s queued clock started: the daemon answers it at
    /// `deadline_ms`.
    InputTimeoutStarted {
        id: InputRequestId,
        deadline_ms: u64,
    },
    /// The turn under way started at this instant, before the TUI followed
    /// it: its clock counts from there.
    TurnSince(Instant),
    /// A turn of the history a reset replays ended so.
    PastTurnEnd(PastTurn),
    /// The turn sent the provider a model request and waits for its
    /// response, as an in-process step start shows.
    Requesting,
    /// The turn asks the provider again, and why when the daemon said
    /// more than that it retries.
    Retrying(Option<ProviderRetryHint>),
    /// Status-line feedback.
    Status(String),
    /// The session follows its restarted daemon again, as the text says.
    Reconnected(String),
    Notice(String),
    /// A background result or a child's message the model was given, as
    /// the card an in-process turn shows for it.
    Card(Box<rho_protocol::display::NotificationCard>),
    Error(String),
}

/// A step of an interactive login the daemon runs for the TUI.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum LoginUpdate {
    /// What the person must do to finish it.
    Prompt { login: LoginId, prompt: LoginPrompt },
    Finished {
        login: LoginId,
        outcome: LoginOutcome,
        /// The model lists the daemon fetched once it saved the login.
        refreshed: Vec<rho_protocol::ModelListRefresh>,
    },
    /// The connection it belonged to closed, which cancelled it.
    Lost,
}

/// Whether the session runs a turn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum TurnState {
    /// The turn waits in line for a slot: before it starts, or to go on
    /// after it gave its slot back.
    Queued,
    /// A turn runs.
    Running,
    /// The turn waits for an answer to one of its input requests.
    WaitingForInput,
    /// No turn runs; the last one ended so. The end is the one its receipt
    /// says, or `None` when there is none to add.
    Resting(Rest, Option<TurnEnd>),
}

/// How a session at rest got there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Rest {
    /// No turn has run, or the last one completed.
    Ready,
    /// The last turn was cancelled, or the daemon stopped before it ended.
    Interrupted,
    /// The last turn failed, or ran out of time, for this reason.
    Failed { error: String },
    /// The TUI no longer follows the session: the attachment ended, and an
    /// error row says why. Its turn may still run in the daemon.
    Unfollowed,
}

/// Reads one daemon session's events into [`DaemonView`]s.
#[derive(Default)]
pub(super) struct DaemonEvents {
    pub(super) awaiting_persistent: bool,
    /// The hooks the session runs without, as its attach answered, for once
    /// the replay is over.
    pub(super) missing_hooks: Vec<rho_protocol::MissingHook>,
    /// The message the last text chunk extended, and its kind.
    open_message: Option<(StreamKind, MessageId)>,
    /// What the turn's last agent message said so far, which its answer
    /// completes when chunks went missing.
    reply: StreamedReply,
    cards: OpenCards,
    /// Why a turn failed, which that turn's `failed` job state shows.
    failure: Option<(TurnId, String)>,
    ends: TurnEnds,
    compact_turn: CompactTurn,
    compactions: DaemonCompactions,
    /// Where the replay under way ends, as its attach answered: the job's
    /// state, and the turn it is of. `None` once the replay is over.
    replay_end: Option<(JobState, Option<TurnId>)>,
    /// When the turn the replay ends under way started, as its attach
    /// answered; taken once the replay is over.
    turn_since: Option<Instant>,
    /// Whether the last replay is a reset: history, where a tail holds
    /// only events the TUI has yet to see.
    reset: bool,
    pub(super) shown_turn: ShownTurn,
    /// The live title a turn under way holds back. The daemon names a
    /// session seconds into its first turn; saying so then would put the
    /// notice amid the turn's rows, so it follows the turn's rest.
    held_title: Option<String>,
    inputs: OpenInputs,
    handoff_need: HandoffNeed,
    /// What the bot said, if the session is a talk with it.
    pub(super) talk: Option<BotTalk>,
    /// The model the launch asked for, which waits for the replay to say
    /// whether switching to it hands conversation off.
    launch_switch: Option<LaunchSwitch>,
}

/// Where a turn that a `/compact` prompt started stands, from its
/// compaction starting until the TUI is told the turn is over
/// ([`DaemonView::CompactTurnOver`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum CompactTurn {
    #[default]
    None,
    UnderWay,
    /// Its job rested in a reset's history, which shows no rest. The TUI
    /// may still show the turn busy, so it is over only once the replay's
    /// end rests it, or something later in the replay follows it.
    RestedUnshown,
}

impl DaemonEvents {
    /// Those of `session`, which works in `workspace`.
    pub(super) fn of(session: &SessionId, workspace: &Path) -> Self {
        Self {
            talk: BotTalk::of(session, workspace),
            ..Self::default()
        }
    }

    /// The same session in replay mode, with no live inputs or open tools.
    pub(super) fn history_page(&self) -> Self {
        Self {
            reset: true,
            replay_end: Some((JobState::Idle, None)),
            talk: self.talk.as_ref().map(BotTalk::again),
            ..Self::default()
        }
    }

    /// A reset starts over; a tail preserves rows and open cards, but
    /// rebuilds input prompts from the attachment and its replay.
    pub(super) fn replay(&mut self, replay: Replay) -> DaemonView {
        match replay {
            Replay::Reset => {
                // The launch's switch outlives a reset before the first
                // replay ended, which a reattach brings.
                *self = Self {
                    reset: true,
                    shown_turn: self.shown_turn.across_reset(),
                    talk: self.talk.as_ref().map(BotTalk::again),
                    launch_switch: self.launch_switch.take(),
                    ..Self::default()
                };
                DaemonView::Clear
            }
            Replay::Tail => {
                self.reset = false;
                DaemonView::InputsReset
            }
        }
    }

    /// The talk with the bot that the session is.
    pub(super) fn bot(&self) -> Option<rho_bot::SavedTalk> {
        self.talk.as_ref().map(|talk| talk.shown().clone())
    }

    /// Starts an attachment whose response lists `inputs` as the requests
    /// open now and says its replay ends with the job in `state`, of turn
    /// `turn`, under way since `turn_since` if it is. The replay follows,
    /// until [`Self::end_replay`]: none of its input requests shows before
    /// then, nor `launch`, the switch the launch asked for.
    pub(super) fn attached(
        &mut self,
        inputs: Vec<InputRequest>,
        state: JobState,
        turn: Option<TurnId>,
        turn_since: Option<Instant>,
        launch: Option<LaunchSwitch>,
    ) {
        self.inputs.attached(inputs);
        if launch.is_some() {
            self.launch_switch = launch;
        }
        self.replay_end = Some((state, turn));
        self.turn_since = turn_since;
    }

    /// The replay is over, ending where the attach said: whether a turn
    /// runs, then each request still open.
    pub(super) fn finish_attachment(&mut self) -> Vec<DaemonView> {
        let unavailable = std::mem::take(&mut self.awaiting_persistent);
        let mut views = vec![DaemonView::ReplayEnded];
        views.extend(self.end_replay());
        if unavailable {
            views.push(DaemonView::PersistentReasoning(None));
        }
        // None is left to the hooks report: an earlier daemon says nothing.
        let missing = std::mem::take(&mut self.missing_hooks);
        if !missing.is_empty() {
            let missing = missing.iter().map(Into::into).collect();
            views.push(DaemonView::MissingHooks(missing));
        }
        views
    }

    pub(super) fn end_replay(&mut self) -> Vec<DaemonView> {
        let mut views: Vec<_> = self
            .replay_end
            .take()
            .map(|(state, turn)| {
                let past = (self.reset && self.compact_turn == CompactTurn::None)
                    .then(|| self.ends.replayed(state, turn.as_ref()))
                    .flatten()
                    .map(DaemonView::PastTurnEnd);
                let rest = self.turn(state, turn.as_ref());
                // After the rest, which a `/compact` turn the TUI still
                // shows busy rests on as its compaction ended.
                let over = (!state.in_progress())
                    .then(|| self.compact_turn_over())
                    .flatten();
                let since = self
                    .turn_since
                    .take()
                    .filter(|_| state.in_progress())
                    .map(DaemonView::TurnSince);
                let stopped_here = self.shown_turn.rested(state, turn.as_ref());
                past.into_iter()
                    .chain([rest])
                    .chain(over)
                    .chain(since)
                    .chain(stopped_here)
            })
            .into_iter()
            .flatten()
            .collect();
        views.extend(self.inputs.end_replay());
        views.extend(self.launch_switch.take().map(DaemonView::LaunchSwitch));
        views
    }

    /// Whether the launch's switch waits for the replay's end.
    pub(super) fn holds_launch_switch(&self) -> bool {
        self.launch_switch.is_some()
    }

    /// Whether a switch to another model would hand conversation off.
    pub(super) fn has_conversation(&self) -> bool {
        self.handoff_need.has_conversation()
    }

    /// The TUI sent an answer to request `id`.
    pub(super) fn answering(&mut self, id: InputRequestId) {
        self.inputs.answering(id);
    }

    /// The daemon took no answer to request `id`, as `refusal` says.
    pub(super) fn answer_refused(
        &mut self,
        id: InputRequestId,
        refusal: AnswerRefusal,
    ) -> Vec<DaemonView> {
        self.inputs.refused(id, refusal)
    }

    /// What `event` changes. `origin` is who wrote a user message the
    /// person did not, as the daemon sends it beside the event.
    pub(super) fn map(
        &mut self,
        event: SessionEvent,
        origin: Option<MessageOrigin>,
    ) -> Vec<DaemonView> {
        // Whatever a replay holds after a `/compact` turn's unshown rest
        // comes after that turn.
        let mut views: Vec<_> = (self.compact_turn == CompactTurn::RestedUnshown)
            .then(|| self.compact_turn_over())
            .flatten()
            .into_iter()
            .collect();
        views.extend(self.map_event(event, origin));
        views
    }

    fn map_event(&mut self, event: SessionEvent, origin: Option<MessageOrigin>) -> Vec<DaemonView> {
        let missing_reply = self.reply.observe(&event);
        self.handoff_need.observe(&event);
        let unsent = self.talk.as_mut().and_then(|talk| talk.unsent(&event));
        match event {
            SessionEvent::UserMessage { content, steer, .. } => {
                self.end_messages();
                // A replay cut short of the turn's end still ends it here.
                let mut views: Vec<_> = self.compact_turn_over().into_iter().collect();
                views.extend(steer.as_ref().map(kept_as).map(DaemonView::SteerApplied));
                let text = user_text(&content);
                if steer.is_none() {
                    self.compactions.prompted(&text);
                }
                let is_talk = self.talk.is_some();
                match from_discord(origin.as_ref()).filter(|_| is_talk) {
                    Some(said) => views.extend(said),
                    None if text.is_empty() => {}
                    None => views.push(user_view(text, origin.as_ref())),
                }
                views
            }
            SessionEvent::SteeringDelivered { id } => {
                vec![DaemonView::SteerDelivered(kept_as(&id))]
            }
            SessionEvent::AgentMessageChunk { message, text } => {
                vec![self.text(StreamKind::Assistant, message, text)]
            }
            SessionEvent::ThoughtChunk { message, text } => {
                vec![self.text(StreamKind::Reasoning, message, text)]
            }
            SessionEvent::ToolCall(update) => self.tool_call(*update),
            SessionEvent::Plan { entries } => vec![DaemonView::Plan(todo_list(&entries))],
            SessionEvent::Usage {
                used_tokens,
                window_tokens,
                cost_usd_micros,
            } => vec![
                DaemonView::Context {
                    used_tokens,
                    window_tokens,
                },
                DaemonView::Spend(cost_usd_micros),
            ],
            SessionEvent::TokenUsage(tokens) => vec![DaemonView::Tokens(tokens)],
            SessionEvent::Compaction { id, status } => {
                let views = self
                    .compactions
                    .status(id, status, self.replay_end.is_some());
                self.note_command_turn(&views);
                views
            }
            SessionEvent::Handoff {
                compaction,
                handoff,
            } => {
                let views = self.compactions.handoff(compaction, *handoff);
                self.note_command_turn(&views);
                views
            }
            SessionEvent::ResponseDiscarded => {
                // What the provider streamed stays; the retry's text starts
                // new messages below this notice.
                self.end_messages();
                vec![DaemonView::Notice(
                    "the provider restarted its response".into(),
                )]
            }
            // Replayed too: a reset into the turn under way shows the phase
            // its latest event set, as for replayed text.
            SessionEvent::ProviderRequest => vec![DaemonView::Requesting],
            // A replayed retry is history, not what the turn does now.
            SessionEvent::ProviderRetry { .. } if self.replay_end.is_some() => Vec::new(),
            SessionEvent::ProviderRetry {
                reason,
                retry_after_ms,
            } => vec![DaemonView::Retrying(ProviderRetryHint::of(
                reason,
                retry_after_ms,
            ))],
            SessionEvent::Card {
                title,
                plain,
                display,
                ..
            } => {
                // The model was given a result, so what it says next is a
                // later step's.
                self.open_message = None;
                vec![match display {
                    Some(card) => DaemonView::Card(card),
                    None if self.talk.is_some() => DaemonView::Card(Box::new(told(title, plain))),
                    None => DaemonView::Notice(card_text(title, &plain)),
                }]
            }
            SessionEvent::Notice { text } => vec![DaemonView::Notice(text)],
            SessionEvent::PastTurnEnd {
                end,
                duration_ms,
                error,
            } => {
                self.end_messages();
                let row = self.ends.saved(end, duration_ms);
                error
                    .map(|error| DaemonView::Error(error.message))
                    .into_iter()
                    .chain(row.map(DaemonView::PastTurnEnd))
                    .chain(unsent)
                    .collect()
            }
            SessionEvent::TurnEnded { turn, outcome } => {
                self.compactions.turn_ended();
                let history = self.reset && self.replay_end.is_some();
                let shows = history && self.compact_turn == CompactTurn::None;
                let past = self.ends.ended(&turn, &outcome, shows);
                let told = history && self.ends.told();
                let mut views = self.turn_ended(turn, outcome, missing_reply);
                // The saved turns' own ends told their reasons.
                views.retain(|view| !(told && matches!(view, DaemonView::Error(_))));
                views.extend(past.map(DaemonView::PastTurnEnd));
                views.extend(unsent.filter(|_| !told));
                self.end_messages();
                views
            }
            // A replayed rename only sets the title, which the attach
            // already showed; a live one says so too, but not in a bot's talk,
            // where Rho names the session.
            SessionEvent::TitleChanged { title }
                if self.inputs.replaying() || self.talk.is_some() =>
            {
                // A notice held since before the replay says this title,
                // not the one it replaced.
                if let Some(held) = &mut self.held_title {
                    held.clone_from(&title);
                }
                vec![DaemonView::Title(title)]
            }
            SessionEvent::TitleChanged { title } if self.shown_turn.is_under_way() => {
                self.held_title = Some(title.clone());
                vec![DaemonView::Title(title)]
            }
            SessionEvent::TitleChanged { title } => {
                vec![title_notice(&title), DaemonView::Title(title)]
            }
            SessionEvent::State { state, turn } => {
                if state.in_progress() {
                    self.ends.started();
                }
                let mut views = match &self.replay_end {
                    // A reset's is history, unless it is of the turn the
                    // replay ends under way, which shows busy from where its
                    // rows start; the replay's end says the rest. A tail's is
                    // news, as live.
                    Some((end, under_way))
                        if self.reset
                            && !(end.in_progress()
                                && state.in_progress()
                                && turn == *under_way) =>
                    {
                        Vec::new()
                    }
                    Some(_) | None => vec![self.turn(state, turn.as_ref())],
                };
                let shown = !views.is_empty();
                if !state.in_progress() && self.compact_turn == CompactTurn::UnderWay {
                    if views.is_empty() {
                        self.compact_turn = CompactTurn::RestedUnshown;
                    } else {
                        // After the rest, which a `/compact` turn rests on
                        // as its compaction ended.
                        views.extend(self.compact_turn_over());
                    }
                }
                if !self.shown_turn.is_under_way() {
                    views.extend(self.held_title.take().as_deref().map(title_notice));
                }
                if shown {
                    views.extend(self.shown_turn.rested(state, turn.as_ref()));
                }
                views
            }
            SessionEvent::InputRequested { request } => {
                self.inputs.requested(*request).into_iter().collect()
            }
            SessionEvent::InputResolved { id, resolution } => {
                self.inputs.resolved(id, resolution).into_iter().collect()
            }
            SessionEvent::InputHeld { id } => self.inputs.held(id).into_iter().collect(),
            SessionEvent::InputHolderChanged { id, held_by } => self
                .inputs
                .holder_changed(id, held_by)
                .into_iter()
                .collect(),
            SessionEvent::InputTimeoutStarted { id, deadline_ms } => self
                .inputs
                .timeout_started(id, deadline_ms)
                .into_iter()
                .collect(),
            SessionEvent::PersistentReasoning { enabled } => {
                self.awaiting_persistent = false;
                vec![DaemonView::PersistentReasoning(enabled)]
            }
            SessionEvent::OptionsChanged { options } => {
                vec![DaemonView::Options(options)]
            }
            SessionEvent::CacheWarm {
                warming,
                cost_usd_micros,
            } => vec![DaemonView::CacheWarm {
                warming: warming.map(|progress| WarmProgress {
                    pings: progress.pings,
                    max_pings: progress.max_pings,
                }),
                cost_usd_micros: cost_usd_micros.unwrap_or_default(),
            }],
            // The attach response already said what runs now.
            SessionEvent::Background { .. } if self.replay_end.is_some() => Vec::new(),
            SessionEvent::Background { work } => {
                vec![DaemonView::Background(BackgroundUpdate::Work(work))]
            }
            // Nor what waits.
            SessionEvent::Queue(_) if self.replay_end.is_some() => Vec::new(),
            SessionEvent::Queue(queue) => vec![DaemonView::Queue(*queue)],
            // The TUI shows the turn's state and the background rail; the
            // daemon's own wake turns arrive as turns.
            SessionEvent::Activity { .. } => Vec::new(),
            // The transcript shows no agent change.
            SessionEvent::Agent { .. } => Vec::new(),
            SessionEvent::StartedSessionDefaults(defaults) => vec![DaemonView::ChildSessions(
                super::child_sessions::Update::Defaults(defaults),
            )],
            SessionEvent::StartedSessionsSource(source) => vec![DaemonView::ChildSessions(
                super::child_sessions::Update::Source(source),
            )],
            SessionEvent::Engine {
                engine: runtime,
                capabilities,
            } => vec![DaemonView::Engine(SessionEngine::new(
                runtime,
                capabilities,
            ))],
            SessionEvent::PullRequests { pull_requests } => {
                vec![DaemonView::PullRequests(pull_requests)]
            }
            // The TUI shows no marks.
            SessionEvent::MarkChanged { .. } => Vec::new(),
            // The TUI shows no browser; the agent's tools report what it
            // did.
            SessionEvent::Browser { .. } => Vec::new(),
            SessionEvent::Suggestion { text } => vec![DaemonView::Suggestion(text)],
            // `Unknown`, or an event a newer daemon sends.
            _ => Vec::new(),
        }
    }

    /// Notes a `/compact` or `/handoff` turn starting among `views`.
    fn note_command_turn(&mut self, views: &[DaemonView]) {
        if matches!(
            views,
            [DaemonView::CompactionStarted { command: true }
                | DaemonView::HandoffStarted { command: true, .. }]
        ) {
            self.compact_turn = CompactTurn::UnderWay;
        }
    }

    /// Ends the `/compact` turn under way, if any.
    fn compact_turn_over(&mut self) -> Option<DaemonView> {
        (std::mem::take(&mut self.compact_turn) != CompactTurn::None)
            .then_some(DaemonView::CompactTurnOver)
    }

    /// Whether a turn runs once the job is in `state`, of turn `turn`, as
    /// an event or the attach response says.
    fn turn(&mut self, state: JobState, turn: Option<&TurnId>) -> DaemonView {
        let resting = |rest| {
            let end = self.ends.rested(&rest, turn);
            TurnState::Resting(rest, end)
        };
        let shown = match state {
            JobState::Queued => TurnState::Queued,
            JobState::Running => TurnState::Running,
            JobState::WaitingForInput => TurnState::WaitingForInput,
            JobState::Idle | JobState::Completed => resting(Rest::Ready),
            JobState::Cancelled | JobState::Interrupted => resting(Rest::Interrupted),
            JobState::Failed | JobState::TimedOut => resting(Rest::Failed {
                error: self
                    .failure
                    .take()
                    .filter(|(failed, _)| Some(failed) == turn)
                    .map_or_else(|| "the turn failed".into(), |(_, error)| error),
            }),
            // `Unknown`, or a state a newer daemon sends: shown at rest
            // rather than as a turn that never ends.
            _ => resting(Rest::Ready),
        };
        self.shown_turn.show(&shown, turn);
        DaemonView::Turn(shown)
    }

    fn text(&mut self, kind: StreamKind, message: MessageId, text: String) -> DaemonView {
        let opens = self
            .open_message
            .as_ref()
            .is_none_or(|(open_kind, open)| *open_kind != kind || *open != message);
        self.open_message = Some((kind, message));
        DaemonView::Text {
            kind,
            text,
            opens,
            replayed: self.replay_end.is_some(),
        }
    }

    /// The next text, of any message, starts a new row.
    fn end_messages(&mut self) {
        self.open_message = None;
    }

    fn tool_call(&mut self, update: ToolCallUpdate) -> Vec<DaemonView> {
        // The step's text ends at its calls; the next text starts a row.
        self.open_message = None;
        let said = self.talk.as_mut().and_then(|talk| talk.call(&update));
        let ToolCallUpdate {
            id,
            kind,
            status,
            content,
            display,
            ..
        } = update;
        let Ok(call) = ToolCallId::from_string(id.as_str()) else {
            tracing::debug!(target: "rho_coding_agent::tui::daemon_events", "skipping a daemon tool call without an id");
            return Vec::new();
        };
        let surface = content
            .into_iter()
            .flatten()
            .find_map(|content| match content {
                ToolContent::Surface { surface, messages } => Some(DaemonView::Surface {
                    call: call.clone(),
                    surface,
                    messages,
                    replayed: self.replay_end.is_some(),
                }),
                // Text, images and diffs, which the card shows, a process's
                // terminal, which the process rail shows, or content a newer
                // daemon sends.
                _ => None,
            });
        let card = self.cards.update(id, call, kind, status, display);
        // One cut off before it was sent shows the card it had until then.
        said.unwrap_or_else(|| card.into_iter().chain(surface).collect())
    }

    /// What the end of `turn` shows: the answer text its chunks missed
    /// (`missing_reply`), or how it stopped.
    fn turn_ended(
        &mut self,
        turn: TurnId,
        outcome: TurnOutcome,
        missing_reply: Option<MissingReply>,
    ) -> Vec<DaemonView> {
        match outcome {
            TurnOutcome::Answered { .. } | TurnOutcome::MaxSteps { .. } => missing_reply
                .map(|missing| DaemonView::Text {
                    kind: StreamKind::Assistant,
                    opens: missing.continues.is_none(),
                    text: missing.text,
                    replayed: self.replay_end.is_some(),
                })
                .into_iter()
                .collect(),
            // The job's state follows and says so, once the composer has its
            // queued messages back (#2712).
            TurnOutcome::Cancelled => Vec::new(),
            TurnOutcome::TimedOut { timeout_ms } => {
                let error = format!(
                    "the turn timed out after {}",
                    humantime::format_duration(Duration::from_millis(timeout_ms))
                );
                self.failure = Some((turn, error.clone()));
                vec![DaemonView::Error(error)]
            }
            TurnOutcome::Failed { error } => {
                self.failure = Some((turn, error.message.clone()));
                vec![DaemonView::Error(error.message)]
            }
            // `Unknown`, or an outcome a newer daemon sends.
            _ => Vec::new(),
        }
    }
}

/// The turn the queue lists steer `id` as, if it is one the queue kept.
fn kept_as(id: &SteerId) -> TurnId {
    TurnId::new(id.as_str())
}

/// Says the session's live title changed.
fn title_notice(title: &str) -> DaemonView {
    DaemonView::Notice(format!("session titled: {title}"))
}

#[cfg(test)]
#[path = "daemon_events_tests.rs"]
mod tests;
