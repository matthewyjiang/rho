//! App construction helpers for the interactive TUI.

use std::{sync::Arc, time::Instant};

use rho_providers::credentials::CredentialStore;

use crate::credential_store::AppCredentialStore;

use super::{
    agent_rail::AgentRail,
    app_state::{HistoryUi, InputUi, PendingWorkUi, TurnUi},
    clipboard::SystemClipboard,
    feed_image::picker_from_environment,
    palette::PaletteCaches,
    process_panel::ProcessPanel,
    pull_requests::PullRequests,
    statusline::StatusLine,
    workflow_panel::WorkflowPanel,
    App, StatusSource, StreamUi, TuiBootstrap, UsageUi,
};

impl App {
    pub(super) fn new(
        info: TuiBootstrap,
        program_status_support: super::program_status::ProgramStatusSupport,
    ) -> Self {
        Self::new_with_credentials(info, Arc::new(AppCredentialStore), program_status_support)
    }

    pub(super) fn new_with_credentials(
        info: TuiBootstrap,
        credential_store: Arc<dyn CredentialStore>,
        program_status_support: super::program_status::ProgramStatusSupport,
    ) -> Self {
        // Pickers call `refresh_available_auths()` on open. Sweeping the
        // keyring here would stall the first frame on D-Bus.
        let available_auths = Vec::new();
        let mut info = info;
        info.runtime.max_tool_output_lines = info.runtime.max_tool_output_lines.max(1);
        info.services.auth_unavailable = info.services.auth_unavailable.map(|message| {
            super::daemon_failure::with_login_command(message, &info.runtime.provider)
        });
        let initial_status = info
            .services
            .auth_unavailable
            .as_ref()
            .map(|_| "no providers configured; run /login to sign in".to_string());
        let tasks = super::background_tasks::BackgroundTasks::from_startup(&mut info.services);
        let output_streaming = info.services.settings.output_streaming;
        let prompt_history = super::prompt_history::PromptHistory::new(
            info.services.settings.prompt_history_limit,
            info.services.pending_prompt_history.take(),
        );
        // A `--no-save` launch writes nothing it would have to forget.
        let drafts = super::drafts::Drafts::new(
            (!info.session.no_save)
                .then(crate::paths::rho_dir)
                .and_then(Result::ok)
                .map(|rho_dir| crate::paths::drafts_database_path(&rho_dir)),
        );
        let notifier = super::notifications::TerminalNotifier::new(
            super::notifications::NotificationChannel::detect(|key| std::env::var(key).ok()),
        );
        let (image_picker, scrollback) = match info.services.screen {
            super::TerminalScreen::Alternate => (picker_from_environment(), None),
            // Graphics protocols do not survive the trip into scrollback.
            super::TerminalScreen::Main => {
                (None, Some(super::scrollback_feed::ScrollbackFeed::new()))
            }
        };
        let mut statusline = StatusLine::new(&info.runtime);
        statusline.update_not_saved(info.session.no_save);
        let mut app = Self {
            info,
            terminal_session: None,
            statusline,
            agent_rail: AgentRail::default(),
            process_panel: ProcessPanel::default(),
            workflow_panel: WorkflowPanel::default(),
            daemon_answers: Default::default(),
            surfaces: Default::default(),
            input_ui: InputUi::default(),
            palette_caches: PaletteCaches::default(),
            status_overlay: None,
            unsent_command: None,
            last_status: String::new(),
            status_source: StatusSource::default(),
            should_quit: false,
            ctrl_c_streak: 0,
            turn_finished_attention: false,
            streams: StreamUi {
                mode: output_streaming,
                ..StreamUi::default()
            },
            turn: TurnUi::default(),
            image_picker,
            pending: PendingWorkUi::default(),
            pending_inline_shells: Vec::new(),
            history: HistoryUi::default(),
            scrollback,
            credential_store,
            available_auths,
            exclusive: super::exclusive_screen::ExclusiveOccupant::Session,
            tasks,
            info_tree_deferred: false,
            spend: Default::default(),
            pending_limits: None,
            diff_viewer: None,
            usage: UsageUi::default(),
            model_metadata: None,
            prompt_history,
            drafts,
            left_side_chats: Default::default(),
            suggestion: None,
            held_turns: std::collections::VecDeque::new(),
            start_follow_ups: false,
            model_picker_scope_override: None,
            internal_agent_model_target: None,
            pending_auto_classifier_demote: false,
            agent_editor_session: None,
            sessions_view_opens: None,
            sessions_leftovers: Default::default(),
            daemon_options: None,
            child_sessions: Default::default(),
            persistent_reasoning: None,
            session_engine: Default::default(),
            daemon_option_requests: Default::default(),
            launch_switch: None,
            daemon_title: None,
            daemon_compact_turn: None,
            info_compaction_read: Default::default(),
            awaited_daemon_report: None,
            hooks_refusal_shown: None,
            missing_hooks: Vec::new(),
            daemon_rail: Default::default(),
            pull_requests: PullRequests::launched(Instant::now()),
            pull_request_acts: Default::default(),
            daemon_login: None,
            daemon_settings: None,
            machines: Default::default(),
            config_scope: None,
            sync_read: Default::default(),
            told_approvals: Vec::new(),
            sync_set_up: Default::default(),
            todo_list: None,
            clipboard: Box::new(SystemClipboard::default()),
            media_attach_tasks: Vec::new(),
            composer_attachment_layout_cache: None,

            attach_run_filter: super::attach_picker::WorkspaceRunFilter::RunningOnly,
            attach_disk_candidates: Vec::new(),
            attach_seen_live: std::collections::HashSet::new(),
            last_mouse_position: None,
            painted_links: Default::default(),
            screen_selection: None,
            mcp_argument_completions:
                super::mcp_argument_completion::McpArgumentCompletions::default(),
            daemon_mcp_offers: super::mcp_source::DaemonMcpOffers::default(),
            command_refresh: super::command_refresh::CommandRefresh::default(),
            side_chat: None,
            herdr_sync: Default::default(),
            notifier,
            session_calls: Default::default(),
            window_title: super::window_title::WindowTitle::new(|key| std::env::var(key).ok()),
            program_status: super::program_status::ProgramStatusReporter::new(
                program_status_support,
            ),
            settled_program_status: super::program_status::ProgramStatus::Idle,
        };
        if let Some(status) = initial_status {
            app.set_status(status);
        }
        app
    }
}
