//! Core TUI value types shared across interactive modules.

use std::time::{Duration, Instant};

use super::{
    approval::ApprovalComposer,
    chat_media::ChatMedia,
    commands::{self, CommandSpec},
    doctor_overlay,
    feed_image::FeedImage,
    inline_choice::InlineChoiceModal,
    inline_shell::InlineShellMode,
    limits_command,
    login::SecretInput,
    markdown::{CodeFenceState, StreamLineStart},
    picker::UiPicker,
    questionnaire::QuestionnaireComposer,
    stream::AppendOnlyStream,
    stream_pace::StreamPacer,
    theme::Theme,
};
use crate::drafts::DaemonCopies;
use ratatui::{
    style::{Modifier, Style},
    text::Line,
};
use rho_providers::{
    auth::{login_dispatch::UnconfirmedAuthentication, login_prompt::LoginPrompt},
    model::{
        catalog::{LoginTarget, ModelSelection},
        ContextUsage,
    },
};

#[derive(Clone, Debug)]
pub(super) struct PendingLoginComposer {
    /// What the prompt calls what the login signs in, such as `Codex`.
    pub label: String,
    pub stage: PendingLoginStage,
}

/// How far a pending interactive login got.
#[derive(Clone, Debug)]
pub(super) enum PendingLoginStage {
    /// The daemon prepares its prompt, which an MCP server's discovery can
    /// make take a while.
    Preparing,
    /// What the person opens to sign in, and how the login reaches success.
    Prompted {
        prompt: LoginPrompt,
        finish: PendingLoginFinish,
    },
}

/// How a pending interactive login reaches success.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum PendingLoginFinish {
    /// A background task waits for the provider's callback.
    ProviderCallback,
    /// The provider sends no callback, so Enter means the user approved and
    /// accepts this handle, which the daemon records for `target`.
    UserConfirms {
        target: LoginTarget,
        authentication: UnconfirmedAuthentication,
    },
}

#[cfg(test)]
pub(super) struct ActiveFrame {
    pub(in crate::tui) lines: Vec<Line<'static>>,
}

#[derive(PartialEq, Eq)]
pub(super) struct LiveStreamPreview {
    pub(in crate::tui) kind: StreamKind,
    pub(in crate::tui) text: String,
    /// Whether `text` continues a committed list item, so its first line wraps
    /// as hung continuation rows.
    pub(in crate::tui) line_start: StreamLineStart,
    pub(in crate::tui) include_leading_blank: bool,
}

/// Keyed paint of the live assistant/reasoning preview.
///
/// Dropped when preview identity or committed fence state changes. Hits skip
/// markdown + highlighter clone when width and theme generation match.
#[derive(Debug)]
pub(in crate::tui) struct StreamPreviewRenderCache {
    pub(in crate::tui) width: usize,
    pub(in crate::tui) theme_generation: u64,
    pub(in crate::tui) lines: Vec<Line<'static>>,
}

pub(super) struct SessionHeaderCache {
    pub(in crate::tui) width: usize,
    pub(in crate::tui) update_notice: Option<String>,
    pub(in crate::tui) setup: super::first_run::SetupState,
    pub(in crate::tui) header_hints: super::first_run::HeaderHints,
    /// Rebuild styled header lines when the active theme changes.
    pub(in crate::tui) theme_generation: u64,
    pub(in crate::tui) lines: Vec<Line<'static>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct InteractiveModelSelection {
    pub(in crate::tui) selection: ModelSelection,
    pub(in crate::tui) alias: Option<String>,
}

/// Live assistant/reasoning stream UI state owned by [`super::App`].
#[derive(Default)]
pub(super) struct StreamUi {
    pub(in crate::tui) mode: super::streaming_mode::StreamingMode,
    /// The cycle shortcut chose `mode`, which is not saved: reading the
    /// saved settings again keeps it until a saved change replaces it.
    pub(in crate::tui) mode_from_shortcut: bool,
    pub(in crate::tui) paragraph_boundary: super::streaming_mode::ParagraphBoundary,
    pub(in crate::tui) assistant_stream: AppendOnlyStream,
    pub(in crate::tui) assistant_stream_code_fence: CodeFenceState,
    pub(in crate::tui) reasoning_stream: AppendOnlyStream,
    pub(in crate::tui) reasoning_stream_code_fence: CodeFenceState,
    pub(in crate::tui) current_stream_kind: Option<StreamKind>,
    /// Next opportunity to release held text and refresh the partial preview.
    pub(in crate::tui) stream_tick_deadline: Option<Instant>,
    pub(in crate::tui) live_stream_preview: Option<LiveStreamPreview>,
    pub(in crate::tui) preview_render_cache: Option<StreamPreviewRenderCache>,
    #[cfg(test)]
    pub(in crate::tui) preview_paints: u32,
    /// Provider text waiting to be released into the active stream.
    pub(in crate::tui) hold: String,
    pub(in crate::tui) pacer: StreamPacer,
    /// Notices raised during a message wait for its ordered boundary, not a UI tick.
    pub(in crate::tui) pending_notices: Vec<String>,
}

impl StreamUi {
    pub(super) fn reset(&mut self) {
        self.assistant_stream.reset();
        self.assistant_stream_code_fence = CodeFenceState::default();
        self.reasoning_stream.reset();
        self.reasoning_stream_code_fence = CodeFenceState::default();
        self.current_stream_kind = None;
        self.stream_tick_deadline = None;
        self.set_live_preview(None);
        self.invalidate_preview_cache();
        self.hold.clear();
        self.paragraph_boundary = Default::default();
        self.pacer.reset();
    }

    /// Replace the live preview. Drops the paint cache when identity changes.
    pub(super) fn set_live_preview(&mut self, preview: Option<LiveStreamPreview>) {
        let changed = self.live_stream_preview != preview;
        if changed {
            self.live_stream_preview = preview;
            self.preview_render_cache = None;
        }
    }

    pub(super) fn invalidate_preview_cache(&mut self) {
        self.preview_render_cache = None;
    }

    pub(super) fn loading_streams_active(&self) -> bool {
        !self.hold.is_empty()
            || !self.assistant_stream.is_empty()
            || !self.reasoning_stream.is_empty()
    }
}

/// Cumulative and in-flight usage snapshots shown by the TUI.
#[derive(Default)]
pub(super) struct UsageUi {
    /// What the session has cost, its keep-warm pings aside; the numbers in
    /// `extra` come on top.
    pub(in crate::tui) main_cost_usd_micros: Option<u64>,
    pub(in crate::tui) current_context: Option<ContextUsage>,
    /// In-flight stream estimate while the provider has not reported usage yet.
    pub(in crate::tui) live_stream: super::usage_cost::LiveStreamUsageEstimate,
    /// Non-main spend, claimed once per completed subagent/advisor/ping.
    pub(in crate::tui) extra: ExtraCosts,
    /// The keep-warm counter the followed daemon session's host last
    /// reported: `None` while it warms nothing.
    pub(in crate::tui) daemon_cache_warm: Option<crate::cache_warm::WarmProgress>,
    /// The followed daemon session's whole spend as its host last reported
    /// it, pings included: `None` before any report, `Some(None)` while
    /// nothing had a price. The main cost is this less `extra.cache_warm`.
    pub(in crate::tui) daemon_spend: Option<Option<u64>>,
    /// The tokens the followed daemon session has used, as its host last
    /// reported them, over the same requests as `daemon_spend`. `None`
    /// before any report, which a daemon before 3.35 never sends.
    pub(in crate::tui) tokens: Option<rho_protocol::TokenUsage>,
}

impl UsageUi {
    /// Non-main session cost folded into the statusline total.
    pub(in crate::tui) fn extra_cost_usd_micros(&self) -> u64 {
        self.extra.total()
    }
}

/// Non-main session spend in USD micros, shared by totals and `/info`.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct ExtraCosts {
    pub(super) subagent: u64,
    pub(super) advisor: u64,
    pub(super) cache_warm: u64,
}

impl ExtraCosts {
    pub(super) fn total(self) -> u64 {
        self.subagent
            .saturating_add(self.advisor)
            .saturating_add(self.cache_warm)
    }
}

/// Who put the current status text up. Lets background polls retire their own
/// message without comparing the status against a copy string that a rewording
/// would silently break.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum StatusSource {
    #[default]
    Other,
    ToolSourcesLoading,
    /// The session follows its restarted daemon again.
    Reconnected,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum InputSubmissionMode {
    #[default]
    ParseCommands,
}

#[derive(Debug, Default)]
pub(super) enum ComposerMode {
    #[default]
    Input,
    Picker(UiPicker),
    SecretInput(SecretInput),
    ProxyMonitor(Box<super::proxy_monitor::Wizard>),
    /// A daemon's secret ask: a masked field whose value goes only to the
    /// daemon.
    SecretAsk(super::secret_ask::SecretAskComposer),
    TextInput(super::text_input::TextInput),
    InteractivePending(PendingLoginComposer),
    InlineChoice(InlineChoiceModal),
    Questionnaire(QuestionnaireComposer),
    Approval(ApprovalComposer),
    Panel(PanelOverlay),
    /// Incremental find over the rendered transcript.
    TranscriptSearch(super::transcript_search::TranscriptSearch),
    /// The keyboard is on the transcript's cards.
    Cards(super::card_selection::CardSelection),
    Side,
}

/// Single-pane overlays drawn with the shared panel chrome. They own the
/// keyboard, block turns and setup escape, and render centered, so composer
/// policy treats them as one mode; each variant owns its own content and keys.
#[derive(Debug)]
pub(super) enum PanelOverlay {
    Limits(limits_command::LimitsOverlay),
    Doctor(doctor_overlay::DoctorOverlay),
    Hooks(super::hooks_overlay::HooksOverlay),
    TextView(Box<super::text_view_overlay::TextViewOverlay>),
    Info(Box<super::info_overlay::InfoOverlay>),
    Context(Box<super::context_overlay::ContextOverlay>),
    Spend(Box<super::spend_overlay::SpendOverlay>),
    Todo(super::todo_overlay::TodoOverlay),
    Background(Box<super::background_view::BackgroundView>),
    Sessions(Box<super::sessions_view::SessionsView>),
    Triggers(Box<super::triggers_view::TriggersView>),
    PullRequest(Box<super::pull_request_view::PullRequestView>),
}

impl ComposerMode {
    /// Whether a turn held while external tools load must keep waiting. Every mode
    /// except plain input and the cards owns the keyboard, and during-turn key
    /// routing has no arm for them, so releasing underneath one would leave it
    /// painted but deaf to its own keys.
    pub(super) fn blocks_held_turn_start(&self) -> bool {
        match self {
            Self::Input | Self::Cards(_) => false,
            Self::Picker(_)
            | Self::SecretInput(_)
            | Self::ProxyMonitor(_)
            | Self::SecretAsk(_)
            | Self::TextInput(_)
            | Self::InteractivePending(_)
            | Self::InlineChoice(_)
            | Self::Questionnaire(_)
            | Self::Approval(_)
            | Self::Panel(_)
            | Self::TranscriptSearch(_)
            | Self::Side => true,
        }
    }

    /// Whether this asks the person something for a session: see
    /// [`super::request_focus`].
    pub(super) fn is_request(&self) -> bool {
        match self {
            Self::Approval(_) | Self::Questionnaire(_) | Self::SecretAsk(_) => true,
            Self::Input
            | Self::Picker(_)
            | Self::SecretInput(_)
            | Self::ProxyMonitor(_)
            | Self::TextInput(_)
            | Self::InteractivePending(_)
            | Self::InlineChoice(_)
            | Self::Panel(_)
            | Self::TranscriptSearch(_)
            | Self::Cards(_)
            | Self::Side => false,
        }
    }

    /// Whether a request can wait above this, which keeps the keyboard and
    /// its rows: see [`super::request_focus`].
    pub(super) fn lets_request_wait(&self) -> bool {
        match self {
            Self::Input | Self::Cards(_) => true,
            Self::Approval(_)
            | Self::Questionnaire(_)
            | Self::SecretAsk(_)
            | Self::Picker(_)
            | Self::SecretInput(_)
            | Self::ProxyMonitor(_)
            | Self::TextInput(_)
            | Self::InteractivePending(_)
            | Self::InlineChoice(_)
            | Self::Panel(_)
            | Self::TranscriptSearch(_)
            | Self::Side => false,
        }
    }

    pub(super) fn is_centered_overlay(&self) -> bool {
        match self {
            Self::Picker(picker) => picker.is_overlay(),
            Self::Panel(_) | Self::Side => true,
            _ => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PasteSegment {
    pub(in crate::tui) start: usize,
    pub(in crate::tui) marker_len: usize,
    pub(in crate::tui) content: String,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct QueuedPrompt {
    pub(in crate::tui) prompt: String,
    pub(in crate::tui) display_prompt: String,
    pub(in crate::tui) paste_segments: Vec<PasteSegment>,
    pub(in crate::tui) media: Vec<ChatMedia>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct InputDraft {
    pub(in crate::tui) input: String,
    pub(in crate::tui) paste_segments: Vec<PasteSegment>,
    pub(in crate::tui) submission_mode: InputSubmissionMode,
    pub(in crate::tui) shell_mode: Option<InlineShellMode>,
}

/// Typed text the message box shows no longer, as history is recalled over it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct RecalledOver {
    pub(in crate::tui) draft: InputDraft,
    /// The messages it came from: sending what was recalled must not take
    /// them out of the queue.
    pub(in crate::tui) copies: DaemonCopies,
}

impl From<&str> for QueuedPrompt {
    fn from(prompt: &str) -> Self {
        Self {
            prompt: prompt.to_string(),
            display_prompt: prompt.to_string(),
            paste_segments: Vec::new(),
            media: Vec::new(),
        }
    }
}

impl PasteSegment {
    pub(super) fn end(&self) -> usize {
        self.start + self.marker_len
    }
}

#[derive(Clone, Debug)]
pub(super) struct CommandChoice {
    pub(in crate::tui) name: String,
    pub(in crate::tui) usage: String,
    pub(in crate::tui) description: String,
    pub(in crate::tui) kind: CommandChoiceKind,
}

impl CommandChoice {
    /// The cells the usage needs to show its name whole, the part that tells
    /// one row from another, with ` …` for an argument hint that is cut.
    pub(super) fn name_width(&self) -> usize {
        let name = self.name.trim_end();
        let end = self.usage.find(name).map_or(0, |start| start + name.len());
        let (name, hint) = self.usage.split_at(end);
        super::display_width(name) + super::display_width(hint).min(2)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum HistoryScroll {
    #[default]
    Bottom,
    /// The start, also while rows that belong above are still missing.
    Top,
    Manual {
        top_line: usize,
    },
}

impl HistoryScroll {
    /// The same position after rows came in above it, or went.
    pub(super) fn moved(self, by: isize) -> Self {
        match self {
            Self::Bottom | Self::Top => self,
            Self::Manual { top_line } => Self::Manual {
                top_line: top_line.saturating_add_signed(by),
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum CommandChoiceKind {
    Builtin(&'static CommandSpec),
    BuiltinArgument(&'static commands::CommandArgumentChoice),
    /// A daemon-advertised command, completed verbatim and resolved by its host.
    SessionCommand {
        input: commands::CommandInput,
    },
    /// One value a server suggested for the prompt argument under the cursor.
    /// Carries the char range it fills so picking it settles that argument
    /// alone, leaving the command and any other arguments as typed.
    McpPromptArgument {
        value: std::ops::Range<usize>,
    },
    /// A skill for the `$` mention under the cursor. Carries the token's char
    /// range, so picking it rewrites that mention alone.
    SkillMention {
        token: std::ops::Range<usize>,
    },
}

/// Clock for the live elapsed decoration: preserved across card replacement,
/// started when a card is first seen running, absent otherwise.
pub(super) fn live_started_at(
    previous: Option<&ToolEntry>,
    status: rho_protocol::display::ToolCardStatus,
) -> Option<Instant> {
    previous.and_then(|entry| entry.started_at).or_else(|| {
        matches!(status, rho_protocol::display::ToolCardStatus::Running).then(Instant::now)
    })
}

/// Keyed paint of one live tool card.
///
/// Lives on [`ToolEntry`] so card replacement drops it. Hits skip syntect.
/// Elapsed ticks reuse the highlighted header and rebuild only timeout facts.
pub(in crate::tui) struct LiveCardRenderCache {
    pub(in crate::tui) width: usize,
    pub(in crate::tui) max_tool_output_lines: usize,
    pub(in crate::tui) max_image_height: u16,
    pub(in crate::tui) theme_generation: u64,
    pub(in crate::tui) syntax_ready: bool,
    pub(in crate::tui) expanded: bool,
    pub(in crate::tui) toggleable: bool,
    pub(in crate::tui) elapsed_label: Option<String>,
    pub(in crate::tui) last_fact_is_end: bool,
    pub(in crate::tui) prefix_len: usize,
    pub(in crate::tui) header: Vec<Line<'static>>,
    pub(in crate::tui) body: Vec<Line<'static>>,
    pub(in crate::tui) lines: Vec<Line<'static>>,
    #[cfg(test)]
    pub(in crate::tui) paints: u32,
}

impl std::fmt::Debug for LiveCardRenderCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiveCardRenderCache")
            .field("width", &self.width)
            .field("max_tool_output_lines", &self.max_tool_output_lines)
            .field("max_image_height", &self.max_image_height)
            .field("theme_generation", &self.theme_generation)
            .field("expanded", &self.expanded)
            .field("toggleable", &self.toggleable)
            .field("elapsed_label", &self.elapsed_label)
            .field("body_lines", &self.body.len())
            .finish_non_exhaustive()
    }
}

#[derive(Debug)]
pub(super) struct ToolEntry {
    /// The single host-owned presentation for this row.
    /// In-place body edits must clear [`Self::render_cache`]; replacement
    /// through [`Self::new`] drops it automatically.
    pub(in crate::tui) presentation: rho_protocol::display::Presentation,
    pub(in crate::tui) expanded: bool,
    /// How a notification card shows while collapsed.
    pub(in crate::tui) fold: CardFold,
    pub(in crate::tui) image: Option<FeedImage>,
    /// Wall clock for live shell elapsed (`timeout … · 1.2s`) while a shell
    /// call runs. Set when a tool starts running; preserved across card
    /// updates; absent on historical, finished, interrupted, and preview rows.
    pub(in crate::tui) started_at: Option<Instant>,
    /// The person ran it, with `!`.
    pub(in crate::tui) of_person: bool,
    /// Live-layout paint cache. Boxed so [`Entry::Tool`] stays small; not cloned.
    pub(in crate::tui) render_cache: Option<Box<LiveCardRenderCache>>,
    /// What find sees of the card while it is folded. Not cloned.
    pub(in crate::tui) folded_rows: Option<Box<super::folded_search::FoldedRows>>,
}

impl Clone for ToolEntry {
    fn clone(&self) -> Self {
        Self {
            presentation: self.presentation.clone(),
            expanded: self.expanded,
            fold: self.fold,
            image: self.image.clone(),
            started_at: self.started_at,
            of_person: self.of_person,
            render_cache: None,
            folded_rows: None,
        }
    }
}

impl ToolEntry {
    pub(in crate::tui) fn visible_in_zen(&self) -> bool {
        matches!(
            &self.presentation,
            rho_protocol::display::Presentation::Notification(message)
                if matches!(message.visibility, rho_protocol::display::NotificationVisibility::Conversation)
        )
    }

    /// Whether it stands among the messages of a bot's talk: a message, what
    /// the person ran, or questions with their answers.
    pub(in crate::tui) fn is_said(&self) -> bool {
        self.visible_in_zen()
            || self.of_person
            || super::daemon_answers::is_questions(&self.presentation)
    }

    /// The card of a command the person ran with `!`.
    pub(in crate::tui) fn of_person(card: rho_protocol::display::ToolCard) -> Self {
        Self {
            of_person: true,
            ..Self::new(card, /*expanded*/ true, None, None)
        }
    }

    pub(in crate::tui) fn new(
        presentation: impl Into<rho_protocol::display::Presentation>,
        expanded: bool,
        image: Option<FeedImage>,
        started_at: Option<Instant>,
    ) -> Self {
        Self {
            presentation: presentation.into(),
            expanded,
            fold: CardFold::Preview,
            image,
            started_at,
            of_person: false,
            render_cache: None,
            folded_rows: None,
        }
    }

    /// The entry, its notification card showing as `fold` says while
    /// collapsed.
    pub(in crate::tui) fn folded(mut self, fold: CardFold) -> Self {
        self.fold = fold;
        self
    }
}

/// How a collapsed notification card shows; expanded, it shows whole.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::tui) enum CardFold {
    /// Its routing, and its body up to the preview budget.
    Preview,
    /// Its title alone, on one line, as a message relayed into the
    /// conversation shows ([`super::sent_message`]).
    Line,
}

#[derive(Clone, Debug)]
pub(super) enum Entry {
    User(String),
    Assistant(AssistantEntry),
    /// By another than the person, in a talk with the bot.
    Said(super::bot_talk::Said),
    Reasoning(ReasoningEntry),
    Tool(ToolEntry),
    /// An A2UI surface, under the card of the `ui` call that showed it.
    Surface(super::surface::SurfaceEntry),
    Notice(String),
    /// Like a notice, about something that waits for the person.
    Alert(String),
    Changelog(Box<crate::changelog::ChangelogDisplay>),
    Error(String),
}

/// Streamed assistant text plus the receipt that closes its turn, if it did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct AssistantEntry {
    pub(in crate::tui) text: String,
    pub(in crate::tui) receipt: Option<super::turn_end::TurnReceipt>,
}

impl AssistantEntry {
    pub(super) fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            receipt: None,
        }
    }

    pub(super) fn receipt_only(receipt: super::turn_end::TurnReceipt) -> Self {
        Self {
            text: String::new(),
            receipt: Some(receipt),
        }
    }

    pub(super) fn push_str(&mut self, text: &str) {
        self.text.push_str(text);
    }
}

impl From<&str> for AssistantEntry {
    fn from(text: &str) -> Self {
        Self::new(text)
    }
}

impl From<String> for AssistantEntry {
    fn from(text: String) -> Self {
        Self::new(text)
    }
}

/// Streamed reasoning text plus optional post-phase thought duration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ReasoningEntry {
    pub(in crate::tui) text: String,
    pub(in crate::tui) thought_for: Option<Duration>,
}

impl ReasoningEntry {
    pub(super) fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            thought_for: None,
        }
    }

    pub(super) fn summary_only(thought_for: Duration) -> Self {
        Self {
            text: String::new(),
            thought_for: Some(thought_for),
        }
    }
}

impl From<&str> for ReasoningEntry {
    fn from(text: &str) -> Self {
        Self::new(text)
    }
}

impl From<String> for ReasoningEntry {
    fn from(text: String) -> Self {
        Self::new(text)
    }
}

impl Entry {
    pub(super) fn is_provider_replaceable(&self) -> bool {
        matches!(self, Self::Assistant(_) | Self::Reasoning(_))
    }

    /// Whether this is a tool call that has not ended yet.
    pub(super) fn is_running_tool(&self) -> bool {
        use rho_protocol::display::{Presentation, ToolCardStatus};
        let Self::Tool(tool) = self else {
            return false;
        };
        match &tool.presentation {
            Presentation::Card(card) | Presentation::SummaryCard(card) => {
                card.status == ToolCardStatus::Running
            }
            Presentation::Notification(_) => false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum StreamKind {
    Assistant,
    Reasoning,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PasteBurstKey {
    Char(char),
    Enter,
}

impl StreamKind {
    pub(super) fn style(self) -> Style {
        match self {
            Self::Assistant => Theme::text(),
            Self::Reasoning => Theme::dim().add_modifier(Modifier::DIM),
        }
    }

    pub(super) fn entry(self, text: String) -> Entry {
        match self {
            Self::Assistant => Entry::Assistant(text.into()),
            Self::Reasoning => Entry::Reasoning(ReasoningEntry::new(text)),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum StreamControl {
    Continue,
    Interrupt,
    Resize,
    ApprovalResolved,
}

/// A prompt that blocks the agent until the user answers it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum UserWait {
    Approval,
    Questionnaire,
    /// A daemon's secret ask.
    Secret,
}

impl UserWait {
    pub(super) const fn message(self) -> &'static str {
        match self {
            Self::Approval => "waiting for approval",
            Self::Questionnaire => "waiting for your answers",
            Self::Secret => "waiting for a secret",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum HistoryDirection {
    Previous,
    Next,
}
