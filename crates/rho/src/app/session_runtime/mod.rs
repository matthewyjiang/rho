//! The UI-free session runtime: one per thread, owning a built session, its
//! file, and the state between prompts.
//!
//! A host opens it with [`SessionRuntime::open_new`] or
//! [`SessionRuntime::open_saved`] (see `open.rs`), drives it, and shows what
//! it reports, holding it exclusively for each prompt or setting change.
//! Nothing here knows a wire protocol or a client: hosts parse their own
//! requests and map the runtime's results, events, and errors back to
//! theirs. Only why a turn failed is named here (see `failure.rs`), as the
//! session's file keeps it.
//!
//! Between prompts a host calls the runtime's settings cores directly:
//! permission mode, model and provider switches, reasoning level, and fast
//! mode. Hosts read the session only through narrow accessors, never the
//! SDK session itself, so all changes go through the runtime. A prompt starts
//! with [`SessionRuntime::begin_prompt`] (see `prompt.rs`), whose
//! [`PromptScope`] every in-prompt call takes, so only a begun prompt runs
//! the command cores (`/compact`, `/workflow:`, `/agent:` rebinds) or a
//! model turn. A host runs a prompt's model turn through
//! [`SessionRuntime::run_prompt_turn`] (see `prompt_turn.rs`) with a
//! [`TurnView`], which opens each turn's [`TurnIo`] and, while the turn runs,
//! shows the [`SessionEvent`]s it sends and answers its requests with
//! [`TurnControl`]s (see `events.rs`). The turn saves itself, runs the
//! session hooks, keeps background work going across prompts, and, on the
//! session's first prompt, asks the host to name the session (see
//! `title.rs`); `run_prompt_turn` then hands off a plan the turn
//! answered and runs the implementation turn it may ask for. The host maps
//! the prompt's end to its own reply.
//!
//! A prompt's cancel and steering go through the runtime's
//! [`SessionHandle`], which the host shares with whoever cancels or steers
//! prompts or closes the session, so a cancel that arrives while a prompt
//! is still starting cancels its run once it exists.

use std::{collections::BTreeSet, path::Path};

use rho_providers::model::models_dev;

use crate::{
    added_dirs::AddedDirs,
    app::{agent_binding::BoundAgent, session_assembly::BuiltSession},
    config::mcp::McpConfig,
    config::{Config, ConversationModel},
    display_transcript::NotificationRow,
};
use rho_other_agents::permission::PermissionMode;

mod added_dirs;
mod advisor;
mod agent;
pub(in crate::app) mod agent_catalog;
mod approval_policy;
mod build;
mod cache_warm;
mod codemode;
mod compact;
mod context;
mod credentials;
mod current_mcp;
mod delegation;
mod events;
mod failure;
mod handle;
mod handoff;
mod host_prompt;
mod inspect;
mod instructions;
mod left_out;
mod mode;
mod open;
mod origin_stamp;
mod persist;
mod persistent;
mod prompt;
mod prompt_gate;
mod prompt_turn;
mod providers;
mod pump;
mod ran_on;
mod saved_settings;
mod session_tools;
mod settings;
mod shown_outputs;
mod started_sessions;
mod subagent_links;
mod switch;
#[cfg(test)]
mod test_support;
mod title;
mod tool_sources;
mod tree;
mod turn;
mod turn_anchor;
mod workflow;
mod workspace_rewind;

use crate::app::background_delivery::HeldNotices;
pub(crate) use added_dirs::AddDirError;
pub(crate) use agent::AgentTask;
pub(crate) use approval_policy::{
    ensure_auto_classifier_model, ApprovalPolicy, UnattendedApprovals,
};
#[cfg(test)]
pub(in crate::app) use build::session_config;
pub(crate) use build::{
    CacheWarming, ChildAgents, HostCapabilities, IdleTurns, QuestionSupport, RunShape,
    SessionBuild, SessionLaunch, SessionRole, SessionUse,
};
pub(crate) use compact::SavedCompaction;
pub(crate) use credentials::CredentialFailure;
use credentials::SessionCredentials;
pub(crate) use current_mcp::CurrentMcp;
pub(crate) use delegation::BackgroundWait;
pub(crate) use events::{
    cancelled_approval, ApprovalId, InsertedMessage, PlanApprovalId, PlanApprovalRequest,
    SecretAskId, SessionEvent, TurnControl, TurnKeys,
};
pub(crate) use failure::{failure_kind, turn_error};
pub(crate) use handle::{SessionHandle, SteerError};
pub(crate) use handoff::{PlannedHandoff, UnplannedHandoff};
pub(crate) use host_prompt::saved as saved_host_prompt;
pub(crate) use left_out::LeftOut;
pub(crate) use mode::{config_in_mode, ModeMove, SameMode, SessionPermission};
pub(crate) use open::{subagent_session, NodeSession, SavedHistory, SessionOpening};
pub(crate) use origin_stamp::stamp_origin;
pub(crate) use persist::{KeptSteer, SessionStorage};
pub(crate) use prompt::{PromptScope, REASONING_DEADLINE_REACHED};
pub(crate) use prompt_gate::CancelCause;
pub(crate) use prompt_turn::{PlanReport, TurnView, IMPLEMENT_PLAN};
use saved_settings::SettingsPolicy;
pub(crate) use saved_settings::{kept_model, saved_model};
pub(crate) use session_tools::{NoTools, SessionTools};
pub(crate) use settings::SettingChangeError;
pub(crate) use started_sessions::{
    ChildChoice, ChoiceEditor, ChoiceWrite, StartedMode, StartedModel, StartedSessionDefaults,
    StartedSessions,
};
pub(crate) use switch::{resolve_switch_reasoning, ModelSwitch};
#[cfg(test)]
pub(in crate::app) use test_support::{
    host_woken_runtime_on, idle_woken_runtime_on, reporting_runtime_on, unattended_runtime_on,
    unsaved_unattended_runtime_on, HangUntilCancel,
};
pub(crate) use title::{first_user_message, TitleJob, TitleState};
pub(crate) use tree::{rows_in_file, ListCheckpoints, SelectNodeError, TreeRow};
pub(crate) use turn::{Turn, TurnIo, TurnOutcome, TurnStart};
pub(crate) use workflow::{StartedBy, WorkflowStart};
pub(crate) use workspace_rewind::{
    RewindError, RewindPreview, RewoundConversation, WorkspaceRewind,
};

/// A request the session recognizes but cannot run, such as a TUI-only
/// command, an MCP prompt missing arguments, or `/agent:` on a session that
/// already has history. The message is user-facing.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub(crate) struct CommandRejected(pub(crate) String);

/// [`SessionRuntime::begin_prompt`]'s refusal after a compaction rewrote
/// live state it could not save. Hosts that reload sessions differently
/// say how in their own words.
#[derive(Debug, thiserror::Error)]
#[error("could not continue session: its compacted context was not saved; load the session again")]
pub(crate) struct UnsavedCompaction;

/// The model and auth profile a session runs on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CurrentModel {
    pub(crate) provider: String,
    pub(crate) model: String,
    pub(crate) auth: String,
}

impl From<&ConversationModel> for CurrentModel {
    fn from(chosen: &ConversationModel) -> Self {
        Self {
            provider: chosen.provider.clone(),
            model: chosen.model.clone(),
            auth: chosen.auth.clone(),
        }
    }
}

/// A session opened new or reopened (see `open.rs`), and the state it
/// starts from.
struct OpenedSession {
    /// How the session was built, kept so an agent rebind builds the same
    /// way.
    build: SessionBuild,
    built: BuiltSession,
    storage: SessionStorage,
    /// The agent the session runs as: the launch agent, or for a reopened
    /// child the agent it was saved as.
    agent: BoundAgent,
    /// The auth profile the session's provider uses, which a reopened child
    /// may take from its saved selection.
    auth: String,
    /// Whether the session's bound config chose `auth` or filled it in.
    auth_origin: crate::config::AuthOrigin,
    /// The host's own MCP servers, overlaid on the process config whenever
    /// the session is built again.
    host_mcp: McpConfig,
    /// Launch `--add-dir` values plus the host's own roots.
    added_dirs: AddedDirs,
    permission: SessionPermission,
    /// What the session's provider read its credentials at (#1662).
    credentials: SessionCredentials,
    /// The configured providers the session was built on.
    providers: crate::config::ProviderConfigs,
}

/// One session's runtime: everything a host keeps for a session except how
/// it talks to its client.
pub(crate) struct SessionRuntime {
    persistent_enabled: bool,
    turn_provider: Option<std::sync::Arc<persistent::TurnProvider>>,
    continuation: persistent::Continuation,
    built: BuiltSession,
    storage: std::sync::Arc<SessionStorage>,
    agent: BoundAgent,
    build: SessionBuild,
    host_mcp: McpConfig,
    /// Saved with every snapshot so a TUI resume restores them; a later
    /// reload takes only the roots its request names.
    added_dirs: AddedDirs,
    permission: SessionPermission,
    auth: String,
    /// Whether the config the session was bound on chose `auth`; a session
    /// follows credential writes only on an auth nothing chose (see
    /// [`Self::follow_credentials`]).
    auth_origin: crate::config::AuthOrigin,
    credentials: SessionCredentials,
    /// The configured providers the session's provider, compactor, advisor
    /// and classifier were built on (see `providers.rs`).
    providers: crate::config::ProviderConfigs,
    /// Cancels this runtime's prompts; see [`Self::handle`].
    handle: SessionHandle,
    completed_runs: u64,
    /// How far this runtime got asking to name the session.
    title: TitleState,
    /// Set when a compaction rewrote live state but could not be saved.
    /// Later prompts are refused so the session never diverges further
    /// from its file; a reload starts a fresh runtime from storage.
    unsaved_compaction: bool,
    /// Notices found while opening or rebinding, reported with the next turn,
    /// because hosts such as T3 Code discard live updates while a load is in
    /// flight.
    opening_notices: Vec<String>,
    /// A card the next turn shows the person, for the same reason.
    opening_card: Option<Box<NotificationRow>>,
    /// What [`Self::report_prompt_problems`] already reported.
    reported_prompt_problems: Vec<String>,
    /// Child notice binding kept between prompts, since children outlive them.
    held_notices: Option<HeldNotices>,
    /// Where the questions of the session's subagents go when the host
    /// takes them (see [`Self::host_takes_child_questions`]); `None`, and
    /// its subagents get no questionnaire, otherwise.
    child_questions: Option<
        tokio::sync::mpsc::Sender<crate::app::subagent_host_input::SubagentHostInputRequest>,
    >,
    /// Whether the session's saves record its settings for a reopen.
    settings: SettingsPolicy,
    /// What the sessions this one starts through session control open
    /// with; saved apart from its settings (see `started_sessions.rs`).
    started_sessions: started_sessions::SharedChoice,
    /// Set once checkpoint storage failed or filled: later turns take no
    /// workspace checkpoint.
    checkpoints_paused: bool,
}

impl SessionRuntime {
    /// Reports `notice`, if any, with the next turn.
    pub(crate) fn notice_with_next_turn(&mut self, notice: Option<String>) {
        self.opening_notices.extend(notice);
    }

    /// Shows the person `row` with the next turn. No model reads it.
    pub(crate) fn card_with_next_turn(&mut self, row: NotificationRow) {
        self.opening_card = Some(Box::new(row));
    }

    /// A runtime for `opened`.
    fn new(opened: OpenedSession) -> Self {
        let OpenedSession {
            build,
            built,
            mut storage,
            agent,
            auth,
            auth_origin,
            host_mcp,
            added_dirs,
            permission,
            credentials,
            providers,
        } = opened;
        storage.bind_tools(&built.tools);
        build.host.cache_warming.bind(built.provider.as_ref());
        let settings = SettingsPolicy::of(storage.file());
        let handle = SessionHandle::new(storage.saved_tree().clone());
        let mut runtime = Self {
            persistent_enabled: false,
            turn_provider: persistent::TurnProvider::bind(&built),
            continuation: persistent::Continuation::load(&built.session.snapshot()),
            built,
            storage: std::sync::Arc::new(storage),
            agent,
            build,
            host_mcp,
            added_dirs,
            permission,
            auth,
            auth_origin,
            credentials,
            providers,
            handle,
            completed_runs: 0,
            title: TitleState::Unasked,
            unsaved_compaction: false,
            opening_notices: Vec::new(),
            opening_card: None,
            reported_prompt_problems: Vec::new(),
            held_notices: None,
            child_questions: None,
            settings,
            // Restored from the file a reopen or a fork reads.
            started_sessions: started_sessions::SharedChoice::default(),
            checkpoints_paused: false,
        };
        runtime.report_prompt_problems();
        runtime
    }

    /// Tells the person, with the next turn, which files the session's prompt
    /// lacks: the other models' prompt files it ignored and the AGENTS.md
    /// files that could not be read, each problem once a session. A subagent
    /// only logs them, not to repeat its parent's: a parent that never reads
    /// the model prompts, as one on another runtime, tells nobody, but
    /// `rho doctor` lists them all the same.
    fn report_prompt_problems(&mut self) {
        let ignored = std::mem::take(&mut self.built.prompt.ignored)
            .into_iter()
            .map(|problem| format!("ignored {problem}"));
        let unread = self
            .built
            .prompt_template
            .iter()
            .flat_map(|template| template.unread_instructions())
            .map(ToString::to_string);
        for problem in ignored.chain(unread) {
            if self.reported_prompt_problems.contains(&problem) {
                continue;
            }
            tracing::warn!("{problem}");
            if self.build.run.role.parent().is_none() {
                self.opening_notices.push(problem.clone());
            }
            self.reported_prompt_problems.push(problem);
        }
    }

    pub(crate) fn session_id(&self) -> &rho_sdk::SessionId {
        self.built.session.id()
    }

    pub(crate) fn begin_delivery(&self) {
        if self.agent.builtin_lead() {
            if let Some(inbox) = self.peer_sessions() {
                inbox.begin_lead_delivery();
            }
        }
    }

    /// Whether this session runs the built-in lead, not a namesake.
    pub(in crate::app) fn builtin_lead(&self) -> bool {
        // Reopening can restore a saved custom prompt under today's catalog
        // origin. Check the effective binding, not just the catalog entry.
        self.agent.builtin_lead()
            && crate::agent::builtin_definition(crate::agent::LEAD_AGENT_ID).is_some_and(
                |builtin| self.agent.definition().fingerprint() == builtin.fingerprint(),
            )
    }

    /// The id of the agent the session runs as now, which an `/agent:`
    /// rebind changes.
    pub(crate) fn agent_id(&self) -> &crate::agent::AgentId {
        self.agent.id()
    }

    /// The session's credentials: those of the environment it opened with
    /// (see [`crate::session_environment::SessionEnvironment::credentials`]).
    pub(crate) fn credentials(
        &self,
    ) -> std::sync::Arc<dyn rho_providers::credentials::CredentialStore> {
        self.build.host.environment.credentials()
    }

    /// A read-only view of the session's tools; see [`SessionTools`].
    pub(crate) fn tools(&self) -> SessionTools<'_> {
        SessionTools::of(&self.built.tools)
    }

    /// The configuration file this session was opened with.
    pub(crate) fn config_path(&self) -> &Path {
        &self.build.launch.config_path
    }

    /// The names of the MCP servers the session's client brought, which may
    /// replace the user's of the same name.
    pub(crate) fn host_mcp_servers(&self) -> BTreeSet<String> {
        let invalid = self.host_mcp.invalid_servers.iter();
        self.host_mcp
            .servers
            .keys()
            .chain(invalid.map(|server| &server.identity))
            .cloned()
            .collect()
    }

    /// The context window the session's current model is configured with,
    /// when its catalog entry knows one.
    pub(crate) fn configured_context_window(&self) -> Option<u64> {
        let current = self.current_model();
        model_context_window(&current.provider, &current.model)
    }

    /// The session's workspace directory.
    pub(crate) fn cwd(&self) -> &Path {
        self.storage.cwd()
    }

    /// The session's project trust: what the environment it opened with
    /// granted.
    pub(crate) fn project_trust(&self) -> crate::workspace::ProjectTrusts {
        self.build.host.environment.project_trust()
    }

    /// Who is told what hooks the session misses.
    pub(crate) fn hooks_watch(&self) -> &crate::hooks::Watch {
        self.build.host.environment.watch()
    }

    /// The root the session's tools resolve paths against: the workspace
    /// as the permission layer canonicalized it.
    pub(crate) fn workspace_root(&self) -> &Path {
        &self.permission.workspace_root
    }

    pub(crate) fn permission_mode(&self) -> PermissionMode {
        self.permission.mode
    }

    /// The handle that cancels or steers this runtime's prompts and closes
    /// it. Hosts that publish a session share it.
    pub(crate) fn handle(&self) -> SessionHandle {
        self.handle.clone()
    }

    pub(crate) fn current_model(&self) -> CurrentModel {
        let snapshot = self.built.session.snapshot();
        let identity = snapshot.provider();
        CurrentModel {
            provider: identity.provider.clone(),
            model: identity.model.clone(),
            auth: self.auth.clone(),
        }
    }

    /// Tells the `rho` tool's `info` the model and reasoning level the
    /// session's turns run on now. Its diagnostics start from the config the
    /// session was built with, so every model or reasoning change calls this.
    fn publish_running_on(&self) {
        let identity = self.built.provider.identity();
        self.built.diagnostics.record_running_on(
            &identity.provider,
            &identity.model,
            self.built.session.reasoning_level(),
        );
    }

    pub(super) fn has_model_prompt_file(&self) -> bool {
        self.built.prompt.provenance.is_some()
    }

    /// Which model prompt file the session runs on, as a notice names it.
    /// `None` for a session whose prompt does not follow its model.
    pub(crate) fn model_prompt_notice(&self) -> Option<String> {
        self.built.prompt_template.as_ref().map(|_| {
            crate::app::model_prompt_metadata::provenance_notice(
                self.built.prompt.provenance.as_ref(),
            )
        })
    }

    /// Whether the session keeps a file at all, or lives in memory alone.
    pub(crate) fn persistence(&self) -> crate::session::SessionPersistence {
        self.storage.persistence()
    }

    /// The session's file, once it is saved.
    pub(crate) fn saved_file(&self) -> Option<&crate::session::Session> {
        self.storage.file()
    }

    /// Whether the session has saved its file yet: a new session saves it
    /// with its first prompt.
    pub(crate) fn is_saved(&self) -> bool {
        self.storage.file().is_some()
    }

    /// Tells the session's hooks what it does, for a host that reports
    /// what happens outside a prompt.
    pub(crate) fn hooks(&self) -> rho_sdk::hooks::HookDispatcher {
        self.built.runtime.hooks()
    }

    /// Hands the host the questions the session's subagents ask from now
    /// on, whether or not a prompt runs: a subagent outlives the prompt that
    /// started it, and may ask long after. A session that starts no
    /// subagents takes them too, for those a later `/agent:` rebind may give
    /// it: a reopened rebound session runs as the child but is capped at its
    /// root's tools. `None`, and nothing changes, when nobody can be asked.
    /// Call once.
    // Only the daemon takes them.
    pub(crate) fn host_takes_child_questions(
        &mut self,
    ) -> Option<
        tokio::sync::mpsc::Receiver<crate::app::subagent_host_input::SubagentHostInputRequest>,
    > {
        match self.build.host.questions {
            QuestionSupport::Available => {}
            QuestionSupport::Unavailable => return None,
        }
        let (sender, receiver) = crate::app::subagent_host_input::SubagentHostInputBridge::queue();
        self.child_questions = Some(sender);
        self.send_child_questions_to_host();
        Some(receiver)
    }

    /// Points the session's subagents, as its tools hold them now, at the
    /// host's question queue, when the host takes their questions.
    fn send_child_questions_to_host(&self) {
        if let (Some(sender), Some(manager)) = (&self.child_questions, self.built.tools.subagents())
        {
            manager.bind_host_input_to(sender.clone());
        }
    }

    /// The session as one of the machine's bot, if it is one.
    pub(crate) fn bot(&self) -> Option<&crate::app::bot::BotSession> {
        self.build.host.bot.as_ref()
    }

    /// Whether running background work holds a prompt open, or the host
    /// wakes the idle session once it finishes, as the session's host says
    /// (see [`BackgroundWait::of`]).
    pub(crate) fn background_wait(&self) -> BackgroundWait {
        BackgroundWait::of(self.build.host.children, self.build.host.idle_turns)
    }

    /// The work an earlier daemon's end took from the session.
    pub(crate) fn lost_work(&self) -> Option<&crate::app::lost_work::LostInbox> {
        self.build.host.lost_work.as_ref()
    }

    /// Where notices of the sessions this one started through session
    /// control arrive, when its host delivers them.
    pub(crate) fn peer_sessions(&self) -> Option<&crate::app::peer_sessions::PeerInbox> {
        self.build.host.peer_sessions.as_ref()
    }

    /// Where the session asks its own questions without waiting, when it
    /// reports to its starter.
    pub(crate) fn self_questions(&self) -> Option<&crate::app::self_questions::SelfQuestions> {
        self.build
            .host
            .starter_report
            .as_ref()
            .map(crate::app::starter_report::StarterReport::questions)
    }

    /// Where the session marks its reports to the session that started it,
    /// when it reports to one.
    pub(crate) fn starter_report(&self) -> Option<&crate::app::starter_report::StarterReport> {
        self.build.host.starter_report.as_ref()
    }

    /// Whether background work the session's prompts started still runs or,
    /// as `counted` says, holds a result for the next prompt, which
    /// [`Self::shutdown`] would stop or drop (#1661). A finished service's
    /// result is not counted; see
    /// [`crate::app::background_delivery::BackgroundSources::has_work`].
    pub(crate) fn has_background_work(
        &self,
        counted: crate::app::background_delivery::CountedWork,
    ) -> bool {
        crate::app::background_delivery::has_work(
            &self.built.session.id().to_string(),
            &crate::app::background_delivery::BackgroundSources::of(&self.built.tools),
            self.held_notices.as_ref(),
            counted,
        )
    }

    /// Cancels any prompt, saves the partial follow-up of a compaction
    /// whose window is still open, and tears the session down.
    pub(crate) async fn shutdown(self) {
        self.handle.cancel();
        self.built.diagnostics.flush_unfinished_compaction().await;
        self.built.teardown().await;
    }

    /// Reports to the session's hooks that it ends with its prompt stopped
    /// for `reason`, as a failed run. A cancelled turn reports no session
    /// end, since an attended session goes on after it; a headless host,
    /// whose session ends with its one prompt, calls this before
    /// [`Self::shutdown`] when that prompt was cancelled.
    pub(crate) fn end_stopped(&self, reason: &str) {
        self.dispatch_failed(&format!("stopped: {reason}"));
    }

    fn dispatch_failed(&self, message: &str) {
        self.built.runtime.hooks().session_failed(
            self.built.session.id(),
            rho_sdk::hooks::HookSessionFailureKind::RunFailed,
            message,
        );
    }
}

/// The context window `estimate` fills: `configured`, the window the
/// session's model is configured with, else the one the provider reported
/// with `estimate`, as the TUI context meter measures it. `None` when
/// neither knows.
pub(crate) fn context_window(
    configured: Option<u64>,
    estimate: rho_sdk::ContextEstimate,
) -> Option<u64> {
    configured.or(estimate.reported_context_window())
}

/// `process_config` with the session's current model and auth (see
/// [`Config::run_conversation_on`]).
pub(crate) fn model_scoped_config(current: &CurrentModel, process_config: &Config) -> Config {
    let mut config = process_config.clone();
    config.run_conversation_on(
        current.provider.clone(),
        current.model.clone(),
        current.auth.clone(),
    );
    config
}

fn model_context_window(provider: &str, model: &str) -> Option<u64> {
    models_dev::cached_model_metadata(provider, model)
        .and_then(|metadata| metadata.display_context_window())
}
