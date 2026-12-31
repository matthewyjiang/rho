use anyhow::Context as _;
use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
    sync::Arc,
    time::Duration,
};

use questionnaire::QuestionnaireCancelReason;
use synced_backend::{repaint_every_row, DefaultTerminal};
mod acting_row;
mod activity;
mod add_dir_command;
mod advisor_command;
mod advisor_status;
mod agent_delete;
mod agent_editor;
mod agent_picker;
mod agent_rail;
mod agent_tools_picker;
mod app_construct;
mod app_state;
mod approval;
mod attach_picker;
pub(crate) mod attachment;
mod background_polls;
mod background_tasks;
mod background_view;
mod bot_talk;
mod cache_warm;
mod card_selection;
mod click_sequence;
mod client_settings;
mod clipboard;
mod codemode_command;
mod command_actions;
mod command_block;
mod command_palette;
mod command_refresh;
mod composer;
mod composer_attachments;
mod composer_buffer;
mod composer_chrome;
mod composer_history;
mod composer_pointer;
mod composer_undo;
mod composer_vim;
mod config_input;
mod config_row;
mod context_overlay;
mod copy_interaction;
// The TUI as a daemon client (#1667).
mod daemon_answers;
mod daemon_asks;
mod daemon_background;
mod daemon_compaction;
mod daemon_content;
mod daemon_events;
mod daemon_failure;
mod daemon_gate;
mod daemon_inputs;
mod daemon_job;
mod daemon_jobs;
mod daemon_launch;
mod daemon_login;
mod daemon_options;
mod daemon_processes;
mod daemon_prompt;
mod daemon_reports;
mod daemon_requests;
mod daemon_session;
mod daemon_settings;
mod daemon_settings_read;
mod daemon_started;
mod daemon_subagents;
mod daemon_switch;
mod daemon_transcript;
mod daemon_turn;
mod daemon_workflows;
mod diff_pane;
mod diff_viewer;
mod divider;
mod doctor_overlay;
mod drafts;
mod drag_selection;
mod elapsed;
mod external_editor;
mod external_login;
mod fast_command;
mod feed_image;
mod file_palette;
mod file_picker;
mod first_run;
mod folded_search;
mod frame_context;
mod frame_scheduler;
mod handled_panic;
mod handoff_display;
mod handoff_need;
mod line_editor;
mod line_editor_view;
mod listed_pull_requests;
mod live_history;
mod panel_overlay;
mod text_input;
mod text_links;
mod text_view_overlay;
mod transcript_links;

fn plural_suffix(count: usize) -> &'static str {
    if count == 1 {
        ""
    } else {
        "s"
    }
}

pub(crate) use client_settings::TuiSettings;
pub(crate) use first_run::SetupEntry;
pub(crate) use synced_backend::TerminalScreen;
pub(crate) use terminal_icons::IconScreen;
mod antigravity_login;
mod bedrock_login;
mod changelog_command;
mod chat_media;
mod child_sessions;
mod choice_actions;
mod chrome_pointer;
mod claude_login;
mod composer_layout;
mod copy_actions;
mod custom_provider_login;
mod devin_login;
mod during_turn;
mod exclusive_screen;
mod exit_receipt;
mod help_picker;
mod herdr_resume;
mod history_cache;
mod history_jump;
mod history_soft_settings;
mod hook_actions;
mod hooks_overlay;
mod hooks_trust;
mod info_command;
mod info_overlay;
mod inline_choice;
mod inline_shell;
mod inline_shell_config;
mod key_hints;
mod keybindings;
mod keyboard_modes;
mod kiro_login;
mod limits_command;
mod local_commands;
mod local_diff;
mod login;
mod login_flow;
mod login_pending;
mod login_presentation;
mod login_secret_input;
mod login_target;
mod machines;
mod machines_failures;
mod machines_linking;
mod machines_pages;
mod markdown;
mod markdown_image;
mod masked_input;
mod mcp_actions;
mod mcp_argument_completion;
mod mcp_marks;
mod mcp_picker;
mod mcp_resource;
mod mcp_source;
mod media_attach;
mod message_history;
mod message_queue;
mod message_render;
mod missing_hooks;
mod model_actions;
mod model_cycle;
mod model_names;
mod model_picker;
pub(crate) mod model_prompt_picker;
mod model_switch;
mod models_dev_actions;
mod mouse;
mod mouse_capture;
mod notification_card_render;
mod notifications;
mod older_rows;
mod overlay_panel;
mod palette;
mod palette_pointer;
mod panel_pointer;
mod panel_text;
mod paste_burst;
mod path_links;
mod pending_input;
mod permission_mode;
mod persistent_command;
mod picker;
mod picker_actions;
mod pointer_actions;
mod process_panel;
mod process_peek;
mod program_status;
mod prompt_history;
mod prompt_history_search;
mod provider_actions;
mod provider_attempt;
mod provider_picker;
mod proxy_monitor;
mod pull_request_set;
mod pull_request_view;
mod pull_requests;
mod questionnaire;
mod questionnaire_input;
mod reasoning_metadata;
mod remember_command;
mod render;
mod rendered_entry;
mod request_band;
mod request_focus;
mod run_lifecycle;
mod screen_layout;
mod screen_model;
mod scrollback_feed;
mod scrollbar;
mod secret_ask;
mod sent_message;
mod session_actions;
mod session_attach;
mod session_calls;
mod session_engine;
mod session_requests;
mod session_states;
mod session_title;
mod sessions_view;
mod setup_screen;
mod shell_palette;
mod side_chat;
mod spend_overlay;
mod spend_view;
mod stacked_rail;
mod sync_config;
mod sync_machines;
mod sync_setup;
mod sync_state;
mod syntax;
mod syntax_warmup;
mod todo_overlay;
pub(crate) use syntax_warmup::spawn_syntax_warmup;
mod app_loop;
mod idle_input;
mod reasoning_phase;
mod rewind_actions;
mod skill_actions;
mod skill_mention_completion;
mod skill_picker;
mod startup_prompt;
pub(in crate::tui) mod terminal_graph;
mod transcript_events;
mod transcript_search;
mod turn_end;
// Always compiled: display_version() is used in release TUI chrome.
// Matrix/herdr injection paths stay no-ops outside debug builds.
mod smoke_injection;
mod status_overlay;
mod statusline;
pub(in crate::tui) use statusline::reasoning_is_configurable;
mod running_calls;
mod stream;
mod stream_pace;
mod stream_preview;
mod streaming_mode;
mod subagent_attach;
mod suggestion;
mod surface;
mod synced_backend;
mod take_back;
mod terminal_icons;
mod terminal_probe;
mod terminal_session;
mod text_selection;
mod theme;
mod theme_actions;
mod theme_picker;
mod theme_scheme;
mod theme_terminal;
mod told_calls;
mod tool_call_batch;
mod tool_card_hover;
mod tool_card_render;
mod tool_code;
mod tool_diff;
mod tool_output_ui;
mod tool_search;
mod tree_actions;
mod triggers_view;
mod turn_prompt;
mod usage_cost;
mod view;
mod view_composer;
mod view_scroll;
mod window_title;
mod workflow_hub;
mod workflow_panel;
// Separate full-screen mode for an active workflow run. The chat hub hands off
// through terminal suspend when starting or resuming a run.
mod setting_command;
mod settings_screen;
pub(crate) mod workflow;
mod workspace;
mod zen_tool_run;

mod types;
use types::*;

use activity::{ActivityPhase, ActivityStatus, BackgroundCounts};
use agent_rail::AgentRail;
use app_state::{HistoryUi, InputUi, PendingWorkUi, TurnUi};
use approval::approval_frame;
use chat_media::{
    ChatMedia, ChatTextDocument, ComposerAttachment, MediaAttachId, PendingAttachmentSource,
};
use clipboard::Clipboard;
use copy_interaction::CodeBlockCopyTarget;
use feed_image::FeedImage;
use frame_scheduler::FrameScheduler;
use inline_choice::{
    InlineChoice, InlineChoiceKeyOutcome, InlineChoiceModal, InlineChoiceOption,
    InlineChoicePending,
};
#[cfg(test)]
use inline_shell::InlineShellMode;
#[cfg(test)]
use login::SecretInput;
use paste_burst::PasteBurstEnter;
use picker::{
    sort_items_by_ascii_label, PickerBadge, PickerBadgePlacement, PickerBadgeTone, PickerCursor,
    PickerItem, PickerKeyHints, PickerLayout, TabKey, UiPicker,
};
use process_panel::ProcessPanel;
use questionnaire::{
    questionnaire_frame, questionnaire_notice_text, QuestionAnswerRequest, QuestionnaireReply,
    QuestionnaireResponseChannel,
};
use render::{
    display_width, input_frame, list_picker_frame, session_header_lines, styled_line,
    tool_entry_lines, truncate_one_line, InputFrame, LineFill,
};
use scrollbar::HistoryScrollbar;
use statusline::StatusLine;
use terminal_session::TerminalSession;
use text_selection::{highlight_selection, render_copy_notice, TextSelection};
use theme::Theme;
use turn_prompt::TurnPrompt;
use workflow_panel::WorkflowPanel;

use {
    crate::herdr::{HerdrReporter, HerdrState},
    rho_other_agents::permission::PermissionMode,
    rho_providers::credentials::CredentialStore,
    rho_providers::model::{
        catalog::{self, LoginTarget, ModelSelection},
        favorites, ModelMetadata, ReasoningRequestSource,
    },
    rho_providers::reasoning::ReasoningLevel,
    rho_sessions::app::config_repository::ConfigRepository,
    rho_sessions::commands::{self, CommandId, CommandInvocation},
    rho_sessions::keybindings::Keybindings,
    rho_sessions::session::Session,
};
/// Viewport height used by line-level tests that render without a real terminal.
#[cfg(test)]
const DEFAULT_TUI_HEIGHT: u16 = 18;
const MAX_COMMAND_SUGGESTIONS: usize = 5;
const MIN_COMMAND_DESCRIPTION_WIDTH: usize = 7;
/// Shared cadence for releasing held stream text and refreshing partial previews.
const STREAM_UI_TICK: Duration = Duration::from_millis(24);
const STREAM_PREVIEW_MIN_CHARS: usize = 2;
const HISTORY_SCROLLBAR_REVEAL_DURATION: Duration = Duration::from_millis(1200);
pub(in crate::tui) const HISTORY_MOUSE_SCROLL_LINES: usize = 3;
pub struct TuiBootstrap {
    pub runtime: RuntimeModelView,
    pub session: SessionBootstrap,
    pub services: ApplicationServices,
}

pub struct RuntimeModelView {
    pub cwd: PathBuf,
    pub provider: String,
    pub model: String,
    pub(crate) model_aliases: rho_sessions::model_aliases::ModelAliases,
    pub reasoning: ReasoningLevel,
    pub service_tier: Option<rho_sdk::model::ServiceTier>,
    pub reasoning_source: ReasoningRequestSource,
    pub permission_mode: PermissionMode,
    /// Mirror of the live session's added workspace directories, synced after
    /// `/add-dir`, `/new`, and `/resume`.
    pub(crate) added_dirs: rho_sessions::added_dirs::AddedDirs,
    pub show_reasoning_output: bool,
    pub zen_mode: bool,
    /// The talk with the bot that this session is.
    pub(crate) bot: Option<rho_bot::SavedTalk>,
    /// Show the bot's work in such a talk, not only its messages.
    pub bot_details: bool,
    /// Offer the advisor tool, backed by the `advisor` internal agent's model.
    pub advisor_mode: bool,
    /// Show the keyboard hint block in the session header.
    pub show_header_hints: bool,
    /// Notify through the terminal when a turn finishes or needs the user
    /// while the terminal is unfocused. Ignored under Herdr.
    pub notifications: bool,
    pub auth: String,
    pub internal_agents:
        std::collections::BTreeMap<String, rho_sessions::config::InternalAgentModelConfig>,
    pub favorite_models: Vec<String>,
    pub max_tool_output_lines: usize,
    /// `icons` from the TUI settings.
    pub(crate) icons: rho_sessions::config::IconMode,
    /// What the screen means for icons, as the startup probe found.
    pub(crate) icon_screen: IconScreen,
    pub keybindings: Keybindings,
    /// Inline `[prompt_templates]` from config, overriding live-discovered files
    /// with the same name; see `App::prompt_templates`.
    pub config_prompt_templates: rho_sessions::prompt_templates::PromptTemplates,
    /// Home root for template discovery, injected so tests never read user files.
    pub prompt_template_home: Option<PathBuf>,
}

/// How reasoning appears in the transcript for the current display settings.
///
/// Zen and `show_reasoning_output` collapse into one exclusive policy so call
/// sites never invert complementary booleans.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReasoningChrome {
    /// Stream and store reasoning text in the transcript.
    FullText,
    /// Suppress reasoning text; show live `Thinking...` while the stretch is open.
    ThinkingPlaceholder,
    /// Suppress reasoning text and `Thinking...` (zen mode).
    Hidden,
}

impl RuntimeModelView {
    /// Exclusive reasoning display policy for the current session settings.
    pub(crate) fn reasoning_chrome(&self) -> ReasoningChrome {
        if !self.shows_work_chrome() {
            ReasoningChrome::Hidden
        } else if self.show_reasoning_output {
            ReasoningChrome::FullText
        } else {
            ReasoningChrome::ThinkingPlaceholder
        }
    }

    /// Whether the TUI should render reasoning text for this session.
    pub(crate) fn displays_reasoning_output(&self) -> bool {
        matches!(self.reasoning_chrome(), ReasoningChrome::FullText)
    }

    /// Whether tool cards and reasoning blocks are visible in the transcript.
    ///
    /// Zen mode suppresses that work chrome while keeping the live activity rail
    /// and live subagent or process rows so the session still shows progress. Reasoning text vs
    /// `Thinking...` vs neither is [`Self::reasoning_chrome`]. A bot's talk
    /// without its details suppresses it too.
    pub(crate) fn shows_work_chrome(&self) -> bool {
        !self.is_zen() && !self.shows_only_messages()
    }

    pub(crate) fn history_render_settings(
        &self,
        width: usize,
        max_image_height: u16,
    ) -> history_cache::HistoryRenderSettings {
        history_cache::HistoryRenderSettings {
            width,
            max_tool_output_lines: self.max_tool_output_lines,
            zen_mode: self.is_zen(),
            only_messages: self.shows_only_messages(),
            show_reasoning_output: self.show_reasoning_output,
            theme_generation: theme::Theme::generation(),
            max_image_height,
            path_icons: self.icon_screen.shows_icons(self.icons),
        }
    }

    fn fast_mode_active(&self) -> bool {
        self.service_tier == Some(rho_sdk::model::ServiceTier::Priority)
            && rho_providers::providers::fast_mode::supports_fast_mode(
                &self.provider,
                &self.model,
                &self.auth,
            )
    }
}

pub struct SessionBootstrap {
    /// Invocation-wide policy, retained when starting a new conversation.
    pub no_save: bool,
    pub session_id: Option<String>,
    pub open_sessions_at_start: bool,
    /// Launch options the Herdr resume command repeats.
    pub resume_launch: ResumeLaunchOptions,
    /// Take-once CLI prompt. After the first frame, the TUI submits it as the
    /// first turn once the composer is free.
    pub startup_prompt: Option<String>,
    /// The daemon session this TUI follows.
    pub(crate) daemon: DaemonSession,
}

pub struct ApplicationServices {
    pub(crate) config_repository: ConfigRepository,
    /// Where the TUI draws: the alternate screen, or the main screen in
    /// minimal mode. Fixed for the process.
    pub(crate) screen: TerminalScreen,
    /// The `tui` client settings, theme, and chords read at startup. Toggles
    /// change this copy only; the files are not written.
    pub(crate) settings: TuiSettings,
    /// Set when this launch should open the first-run setup screen, and at
    /// which step. `None` for a returning session.
    pub(crate) first_run: Option<first_run::SetupEntry>,
    pub auth_unavailable: Option<String>,
    pub update_notice: Option<String>,
    /// What an upgrade of a 2.x `config.toml` did, which stderr showed only
    /// before the TUI took the screen. Shown once in the transcript.
    pub(crate) config_upgrade_note: Option<String>,
    pub pending_update_notice: Option<tokio::task::JoinHandle<Option<String>>>,
    pub pending_custom_models: Option<tokio::task::JoinHandle<()>>,
    /// Bat grammar dump loading off the UI thread. First paint stays plain if
    /// this is still running; completion rebuilds history so roles appear.
    pub pending_syntax_warmup: Option<tokio::task::JoinHandle<()>>,
    pub pending_prompt_history: Option<rho_sessions::prompt_history::PromptHistoryLoadHandle>,
    pub diagnostics: rho_sessions::diagnostics::RuntimeDiagnostics,
    pub herdr: HerdrReporter,
}
pub(crate) use daemon_launch::{DaemonLaunch, InitialSettings, LaunchChange};
pub(crate) use daemon_session::DaemonSession;
pub(crate) use exit_receipt::{print_exit_report, ExitReport};
pub use herdr_resume::ResumeLaunchOptions;
#[cfg(test)]
pub(crate) use herdr_resume::{resume_argv, ResumeSelection};
#[cfg(debug_assertions)]
pub(crate) use smoke_injection::seed_matrix_model_cache;

pub(crate) async fn run(mut info: TuiBootstrap) -> anyhow::Result<ExitReport> {
    let screen = info.services.screen;
    let mut terminal = synced_backend::init(screen);
    let probe = terminal_probe::probe_terminal();
    info.runtime.icon_screen = IconScreen::probe(
        screen,
        &terminal_icons::TerminalEnv::from_process(),
        probe.xtversion.as_deref(),
    );
    // After the probe, before the event reader takes stdin.
    let claimed = match screen {
        TerminalScreen::Main => {
            let cursor = terminal.get_cursor_position().ok();
            synced_backend::claim_main_screen(&mut terminal, cursor)
        }
        TerminalScreen::Alternate => Ok(()),
    };
    Theme::initialize_palette(probe.palette);
    Theme::apply_committed(&info.services.settings.theme);
    let herdr = info.services.herdr.clone();
    let started = claimed
        .context("claim the main screen")
        .and_then(|()| smoke_injection::after_terminal_init());
    let result = match started {
        Ok(()) => {
            let mut app = App::new(
                info,
                probe
                    .program_status
                    .with_override(std::env::var("RHO_PROGRAM_STATUS").ok().as_deref()),
            );
            app.spawn_initial_herdr_report();
            app.terminal_session = Some(TerminalSession::acquire(screen));
            let (result, farewell) = app.run(&mut terminal).await;
            notifications::write_to_terminal(&farewell);
            result
        }
        Err(error) => Err(error),
    };
    let _ = herdr.release().await;
    synced_backend::restore(screen);
    result
}

struct App {
    info: TuiBootstrap,
    terminal_session: Option<TerminalSession>,
    statusline: StatusLine,
    agent_rail: AgentRail,
    process_panel: ProcessPanel,
    workflow_panel: WorkflowPanel,
    /// The followed daemon session's input request the TUI shows, and those
    /// waiting behind it.
    daemon_answers: daemon_answers::DaemonAnswers,
    /// The followed daemon session's A2UI surfaces.
    surfaces: surface::Surfaces,
    input_ui: InputUi,
    /// Palette match caches shared by keystroke and render paths.
    palette_caches: palette::PaletteCaches,
    /// Tiny disappearing feedback toast. Write only through [`App::set_status`]
    /// / [`App::notify_status`].
    status_overlay: Option<status_overlay::StatusOverlay>,
    /// The command in the composer that Enter did not send during the turn.
    unsent_command: Option<during_turn::UnsentCommand>,
    /// Last status text for callers that inspect mode feedback.
    last_status: String,
    /// Who owns `last_status`, so a poll can retire its own message.
    status_source: StatusSource,
    should_quit: bool,
    ctrl_c_streak: u8,
    /// Set when a provider turn finished while history was scrolled away from
    /// the bottom, so the jump chip can flag the response until the user
    /// returns to bottom or the next turn starts.
    turn_finished_attention: bool,
    streams: StreamUi,
    turn: TurnUi,
    image_picker: Option<ratatui_image::picker::Picker>,
    pending: PendingWorkUi,
    pending_inline_shells: Vec<inline_shell::PendingShellTask>,
    history: HistoryUi,
    /// Minimal mode's writer of committed rows into native scrollback;
    /// `None` on the alternate screen.
    scrollback: Option<scrollback_feed::ScrollbackFeed>,
    credential_store: Arc<dyn CredentialStore>,
    available_auths: Vec<String>,
    /// Who owns the full terminal. Setup and attach replace session chrome.
    exclusive: exclusive_screen::ExclusiveOccupant,
    /// Background task handles; see `background_tasks`.
    tasks: background_tasks::BackgroundTasks,
    /// `/info` opened while a turn was still writing the tree. Start the read
    /// once the session is idle again, if the overlay is still open.
    info_tree_deferred: bool,
    /// Last `/spend` reports; outlives the overlay.
    spend: spend_overlay::SpendCache,
    pending_limits: Option<limits_command::PendingLimits>,
    /// Open `/diff` popup state; dropped once its picker closes.
    diff_viewer: Option<diff_viewer::DiffViewer>,
    usage: UsageUi,
    model_metadata: Option<ModelMetadata>,
    prompt_history: prompt_history::PromptHistory,
    drafts: drafts::Drafts,
    /// The asides of the sessions this TUI left, by session id.
    left_side_chats: HashMap<String, side_chat::SideChat>,
    /// What the daemon suggests as the next message; see `suggestion`.
    suggestion: Option<String>,
    /// Turns held until MCP connect settles.
    held_turns: VecDeque<idle_input::HeldTurn>,
    /// Explicit all/pinned choice from the scope-toggle key. `None` means
    /// prefer pinned, falling back to all when no pin has auth.
    model_picker_scope_override: Option<model_picker::ModelPickerScope>,
    internal_agent_model_target: Option<agent_picker::AgentModelTarget>,
    /// Set when the user dismisses the startup Auto classifier picker. The next
    /// idle reconcile demotes Auto → Supervised so cancel stays sync and never
    /// needs an optional runtime handle on shared picker Esc paths.
    pending_auto_classifier_demote: bool,
    agent_editor_session: Option<agent_editor::AgentEditSession>,
    /// What the list of sessions that just closed asked to open.
    sessions_view_opens: Option<agent_rail::ChildTarget>,
    sessions_leftovers: sessions_view::Leftovers,
    /// What the `/machines` pages show.
    machines: machines::MachinesUi,
    daemon_options: Option<rho_protocol::SessionOptions>,
    child_sessions: child_sessions::ChildSessions,
    persistent_reasoning: Option<bool>,
    /// What runs the session's turns, and what it cannot do; see
    /// `session_engine`.
    session_engine: Arc<rho_sessions::commands::SessionEngine>,
    daemon_option_requests: daemon_options::OptionRequests,
    /// The launch's `--model` on a saved session, until the person answers
    /// whether it may hand the conversation off.
    launch_switch: Option<model_switch::LaunchSwitch>,
    daemon_title: Option<String>,
    /// Set while the daemon session's turn is a `/compact`; see
    /// `daemon_transcript`.
    daemon_compact_turn: Option<daemon_transcript::DaemonCompactTurn>,
    /// The open `/info` overlay's read of the daemon session's compaction.
    info_compaction_read: daemon_reports::InfoCompactionRead,
    /// The report the person last asked the daemon for and still waits on;
    /// see `daemon_reports`.
    awaited_daemon_report: Option<rho_protocol::SessionReport>,
    /// Why the session's hooks did not reload, as the transcript last said.
    hooks_refusal_shown: Option<String>,
    /// The hooks the session runs without, as last read.
    missing_hooks: Vec<rho_sessions::hooks::MissingHookView>,
    /// The rails' job-list polling for the daemon session.
    daemon_rail: daemon_jobs::DaemonRail,
    /// The session's pull requests, and when to ask for them again.
    pull_requests: pull_requests::PullRequests,
    pull_request_acts: pull_request_view::Acts,
    /// The interactive login the daemon runs for this TUI, if any.
    daemon_login: Option<daemon_login::DaemonLogin>,
    /// The daemon's settings, once read.
    daemon_settings: Option<daemon_settings::DaemonSettings>,
    /// Which machines the open `/config` changes, when this one syncs; `None`
    /// for a page a command opened alone.
    config_scope: Option<sync_config::ConfigScope>,
    sync_read: sync_state::SyncRead,
    /// The approvals last said to wait here.
    told_approvals: Vec<rho_daemon_link::machines_sync::Setting>,
    sync_set_up: sync_setup::SetUp,
    /// Latest native checklist, mirrored for commands while a turn is running.
    todo_list: Option<rho_sessions::tools::todo::TodoList>,
    clipboard: Box<dyn Clipboard + Send>,
    media_attach_tasks: Vec<media_attach::MediaAttachTask>,
    /// Shared composer attachment layout for the current frame/width.
    composer_attachment_layout_cache: Option<composer_attachments::ComposerAttachmentLayoutCache>,

    /// `/attach` starts on running runs; Ctrl-R includes finished transcripts.
    attach_run_filter: attach_picker::WorkspaceRunFilter,
    /// Disk listing captured when `/attach` opens so panel ticks only rematch live rows.
    attach_disk_candidates: Vec<attach_picker::AttachCandidate>,
    /// Run ids seen on the live panel while the picker is open.
    attach_seen_live: std::collections::HashSet<String>,
    last_mouse_position: Option<(u16, u16)>,
    /// Path links the frame being drawn painted over the history pane.
    painted_links: transcript_links::PaintedLinks,
    /// Screen-space drag selection for text outside the history area.
    screen_selection: Option<TextSelection>,
    /// Fetched argument suggestions for the MCP prompt being typed, so palette
    /// matching reads a local cache instead of awaiting a server.
    mcp_argument_completions: mcp_argument_completion::McpArgumentCompletions,
    /// What the session's MCP servers offer, read from the daemon for palette
    /// matching.
    daemon_mcp_offers: mcp_source::DaemonMcpOffers,
    command_refresh: command_refresh::CommandRefresh,
    /// In-memory `/side` aside. Survives overlay close, and waits with its
    /// session while another is followed.
    side_chat: Option<side_chat::SideChat>,
    /// What Herdr last heard about the session, so idle changes are re-sent.
    herdr_sync: herdr_resume::HerdrSync,
    notifier: notifications::TerminalNotifier,
    session_calls: session_calls::SessionCalls,
    window_title: window_title::WindowTitle,
    /// OSC 7501 reports; see `program_status`.
    program_status: program_status::ProgramStatusReporter,
    /// Last turn outcome, deferred until the event loop rests on input.
    settled_program_status: program_status::ProgramStatus,
}

#[cfg(test)]
#[path = "tui/app_tests.rs"]
mod tests;
