//! Runtimes for tests: a plain root agent with every tool, on scripted
//! sessions that need no credentials.

use std::{path::Path, sync::Arc};

use rho_sdk::{
    model::{ModelIdentity, ModelRequest},
    provider::{ModelProvider, ProviderFuture},
    SessionOptions,
};

use super::{
    credentials::SessionCredentials, ApprovalPolicy, ChildAgents, HostCapabilities, LeftOut,
    OpenedSession, QuestionSupport, RunShape, SessionBuild, SessionLaunch, SessionPermission,
    SessionRole, SessionRuntime, SessionStorage, StartedSessions, UnattendedApprovals,
};
use crate::{
    agent::{
        AgentCapabilities, AgentDefinition, AgentId, AgentRuntimeSpec, ModelPolicy, ToolPolicy,
    },
    app::{
        agent_binding::{AgentBinder, AgentInvocation, AgentRole, BoundAgent},
        session_address::Addressed,
        session_assembly::BuiltSession,
    },
    config::Config,
    diagnostics::RuntimeDiagnostics,
    permission_policy::Away,
    session::Session as StoredSession,
    tools::{mcp::McpAuthorizationMode, sdk_registry::AppToolSet},
};
use rho_other_agents::prompt_policy::PromptPolicy;
use rho_pull_requests::PullRequestInbox;

/// A plain root agent, `rho`, with every host tool, bound on `config`.
pub(super) fn root_agent(config: &Config) -> BoundAgent {
    AgentBinder::bind(
        Arc::new(AgentDefinition {
            id: AgentId::new("rho").expect("test agent id"),
            description: "test".into(),
            prompt: PromptPolicy::Extend(String::new()),
            runtime: AgentRuntimeSpec::Rho {
                tools: ToolPolicy::All,
                model: ModelPolicy::Inherit,
                reasoning: None,
            },
            starter_hears: crate::agent::StarterHears::TurnEnds,
            session_model: crate::agent::SessionModel::StartedSessions,
            compact_when_quiet: false,
        }),
        AgentInvocation {
            role: AgentRole::AutomationRoot,
            available_tools: AgentCapabilities::all_host_tools(),
        },
        config,
    )
    .expect("bind test agent")
}

/// A provider on `config`'s model with no scripted turns.
#[cfg(test)]
fn idle_provider(config: &Config) -> Arc<dyn ModelProvider> {
    Arc::new(rho_sdk::provider::ScriptedProvider::new(
        ModelIdentity::new(
            &config.expect_conversation_model().provider,
            "scripted",
            &config.expect_conversation_model().model,
        ),
        Vec::new(),
    ))
}

/// A provider whose every request waits until its run is cancelled, so a
/// turn on it can only end cancelled.
pub struct HangUntilCancel;

impl ModelProvider for HangUntilCancel {
    fn identity(&self) -> ModelIdentity {
        ModelIdentity::new("test", "test", "model")
    }

    fn send_turn<'a>(&'a self, request: ModelRequest<'a>) -> ProviderFuture<'a> {
        Box::pin(async move {
            request.cancellation.cancelled().await;
            Err(rho_sdk::ProviderError::interrupted("cancelled"))
        })
    }
}

/// A tool-less session `id` on `config`'s model, whose provider has no
/// scripted turns.
#[cfg(test)]
pub(super) async fn idle_built(config: &Config, id: rho_sdk::SessionId) -> BuiltSession {
    built_on(config, id, idle_provider(config)).await
}

/// A tool-less session `id` on `provider`.
#[cfg(test)]
pub(super) async fn built_on(
    config: &Config,
    id: rho_sdk::SessionId,
    provider: Arc<dyn ModelProvider>,
) -> BuiltSession {
    let runtime = rho_sdk::Rho::builder()
        .provider_shared(Arc::clone(&provider))
        .build()
        .expect("test runtime");
    built_with(config, id, runtime, provider).await
}

/// A session `id` on the SDK `runtime`, built on `provider` with whatever
/// tools and hooks the test gave it, and no host tools of its own.
pub(super) async fn built_with(
    config: &Config,
    id: rho_sdk::SessionId,
    runtime: rho_sdk::Rho,
    provider: Arc<dyn ModelProvider>,
) -> BuiltSession {
    let session = runtime
        .session(SessionOptions::new().id(id))
        .await
        .expect("test session");
    BuiltSession {
        runtime,
        session,
        provider,
        tools: AppToolSet::disabled(),
        hooks: None,
        approval_receiver: None,
        prompt_template: None,
        prompt: Default::default(),
        next_prompt: Default::default(),
        diagnostics: RuntimeDiagnostics::new(config, crate::usage::Ledger::Disabled),
        tool_sources: None,
        provider_credentials: crate::app::session_assembly::ProviderCredentials::Found,
    }
}

/// A runtime around an [`idle_built`] session, saved in a new file under
/// `root`, which is also its workspace.
#[cfg(test)]
pub(super) async fn idle_runtime(root: &Path, config: &Config) -> SessionRuntime {
    runtime_on(root, config, idle_provider(config)).await
}

/// A runtime around a [`built_on`] session on `provider`, saved in a new
/// file under `root`, which is also its workspace.
#[cfg(test)]
pub(super) async fn runtime_on(
    root: &Path,
    config: &Config,
    provider: Arc<dyn ModelProvider>,
) -> SessionRuntime {
    let stored = StoredSession::create_in_root(root, root).expect("test session file");
    let id = rho_sdk::SessionId::from_string(stored.id()).expect("stored ids are session ids");
    let built = built_on(config, id, provider).await;
    SessionRuntime::for_tests(built, SessionStorage::saved(stored), config)
}

/// A runtime around a [`built_with`] session on the SDK `runtime`, saved in
/// a new file under `root`, which is also its workspace, for a host nobody
/// watches that offers `questions`.
pub async fn unattended_runtime_on(
    root: &Path,
    config: &Config,
    questions: QuestionSupport,
    runtime: rho_sdk::Rho,
    provider: Arc<dyn ModelProvider>,
) -> SessionRuntime {
    let host = HostCapabilities {
        surfaces: None,
        pull_requests: None,
        triggers: None,
        lost_work: None,
        browser: None,
        questions,
        ..HostCapabilities::unattended(
            crate::tools::sdk_registry::test_host(),
            UnattendedApprovals::Alone,
        )
    };
    saved_runtime_on(root, config, host, runtime, provider, |_| None).await
}

/// [`unattended_runtime_on`] for a host that runs the session's children
/// as its own threads, and so wakes the idle session itself, as T3 Code
/// does.
pub async fn host_woken_runtime_on(
    root: &Path,
    config: &Config,
    runtime: rho_sdk::Rho,
    provider: Arc<dyn ModelProvider>,
) -> SessionRuntime {
    let host = HostCapabilities {
        surfaces: None,
        pull_requests: None,
        triggers: None,
        lost_work: None,
        browser: None,
        children: ChildAgents::HostThreads,
        ..HostCapabilities::unattended(
            crate::tools::sdk_registry::test_host(),
            UnattendedApprovals::Alone,
        )
    };
    saved_runtime_on(root, config, host, runtime, provider, |_| None).await
}

/// [`unattended_runtime_on`] for a client that asked the daemon to start a
/// turn when the idle session's background work finishes, as
/// `idle_wake: turn` does. Its tools hold the pull request inbox
/// `pull_requests` gives for its id, and its host an inbox for notices of
/// the sessions it starts, as a daemon session's do.
pub async fn idle_woken_runtime_on(
    root: &Path,
    config: &Config,
    runtime: rho_sdk::Rho,
    provider: Arc<dyn ModelProvider>,
    pull_requests: impl FnOnce(&rho_sdk::SessionId) -> Option<PullRequestInbox>,
) -> SessionRuntime {
    let host = HostCapabilities {
        surfaces: None,
        pull_requests: None,
        triggers: None,
        lost_work: None,
        browser: None,
        peer_sessions: Some(crate::app::peer_sessions::PeerInbox::default()),
        starter_report: None,
        idle_turns: super::IdleTurns::Host,
        cache_warming: super::CacheWarming::Followed(Default::default()),
        ..HostCapabilities::unattended(
            crate::tools::sdk_registry::test_host(),
            UnattendedApprovals::Alone,
        )
    };
    saved_runtime_on(root, config, host, runtime, provider, pull_requests).await
}

/// [`idle_woken_runtime_on`] for a session that reports to a starter, as
/// session control starts one as such an agent, which asks its own
/// questions without waiting and takes their answers in turns the daemon
/// starts.
pub async fn reporting_runtime_on(
    root: &Path,
    config: &Config,
    runtime: rho_sdk::Rho,
    provider: Arc<dyn ModelProvider>,
) -> SessionRuntime {
    let host = HostCapabilities {
        surfaces: None,
        pull_requests: None,
        triggers: None,
        lost_work: None,
        browser: None,
        peer_sessions: Some(crate::app::peer_sessions::PeerInbox::default()),
        starter_report: Some(crate::app::starter_report::StarterReport::to(
            Addressed::Here(rho_sdk::SessionId::new()),
        )),
        idle_turns: super::IdleTurns::Host,
        ..HostCapabilities::unattended(
            crate::tools::sdk_registry::test_host(),
            UnattendedApprovals::Alone,
        )
    };
    saved_runtime_on(root, config, host, runtime, provider, |_| None).await
}

/// A runtime around a [`built_with`] session on the SDK `runtime`, saved in
/// a new file under `root`, which is also its workspace, for `host`, its
/// tools holding the inbox `pull_requests` gives for its id, if any.
async fn saved_runtime_on(
    root: &Path,
    config: &Config,
    host: HostCapabilities,
    runtime: rho_sdk::Rho,
    provider: Arc<dyn ModelProvider>,
    pull_requests: impl FnOnce(&rho_sdk::SessionId) -> Option<PullRequestInbox>,
) -> SessionRuntime {
    let stored = StoredSession::create_in_root(root, root).expect("test session file");
    let id = rho_sdk::SessionId::from_string(stored.id()).expect("stored ids are session ids");
    let inbox = pull_requests(&id);
    let mut built = built_with(config, id, runtime, provider).await;
    if let Some(inbox) = inbox {
        built.tools.set_awaited_for_tests(inbox);
    }
    let mut build = test_build(config, root);
    build.host = host;
    SessionRuntime::for_tests_with(build, built, SessionStorage::saved(stored), config)
}

/// A runtime around a [`built_with`] session on the SDK `runtime`, whose
/// file under `root`, also its workspace, is created on its first save, as
/// a new daemon session's is, for a host nobody watches.
pub async fn unsaved_unattended_runtime_on(
    root: &Path,
    config: &Config,
    runtime: rho_sdk::Rho,
    provider: Arc<dyn ModelProvider>,
) -> SessionRuntime {
    let id = rho_sdk::SessionId::new();
    let built = built_with(config, id.clone(), runtime, provider).await;
    let mut build = test_build(config, root);
    build.host = HostCapabilities::unattended(
        crate::tools::sdk_registry::test_host(),
        UnattendedApprovals::Alone,
    );
    let (file_root, id) = (root.to_path_buf(), id.to_string());
    let storage = SessionStorage::unsaved(
        root.to_path_buf(),
        Box::new(move || {
            StoredSession::create_with_id_in_root_for_test(&file_root, &file_root, &id)
        }),
    );
    SessionRuntime::for_tests_with(build, built, storage, config)
}

/// How a test session is built: as a [`root_agent`] whose host answers its
/// approvals, configured from `workspace_root`.
pub(in crate::app) fn test_build(config: &Config, workspace_root: &Path) -> SessionBuild {
    SessionBuild {
        launch: SessionLaunch {
            config_path: workspace_root.join("rho-test-config.toml"),
            left_out: LeftOut::default(),
            diagnostics: RuntimeDiagnostics::new(config, crate::usage::Ledger::Disabled),
            agent: root_agent(config),
            prompt_suffix: None,
            host_prompt: None,
        },
        host: HostCapabilities {
            surfaces: None,
            pull_requests: None,
            triggers: None,
            lost_work: None,
            browser: None,
            peer_sessions: None,
            starter_report: None,
            questions: QuestionSupport::Unavailable,
            session_secret_asks: crate::tools::request_secret::SessionSecretAsks::Unavailable,
            children: ChildAgents::InProcess,
            idle_turns: super::IdleTurns::Never,
            session_host: crate::tools::sdk_registry::test_host(),
            subagent_pool: crate::app::subagent_pool::SubagentPool::Own,
            environment: Default::default(),
            mcp_authorization: McpAuthorizationMode::NonInteractive,
            approvals: ApprovalPolicy::Host(Away::default()),
            parent_notices: None,
            session_use: super::SessionUse::Run(crate::app::session_assembly::SignIn::Required),
            tool_sources: crate::app::tools_prompt::ToolSourceLoad::Inline,
            cache_warming: crate::app::session_runtime::CacheWarming::None,
            model_requests: None,
            bot: None,
        },
        run: RunShape {
            role: SessionRole::Daemon,
            max_steps: None,
            hook_labels: Default::default(),
        },
    }
}

impl SessionRuntime {
    /// A runtime around `built`, saved through `storage`, made as
    /// [`test_build`] says with the storage's workspace.
    #[cfg(test)]
    pub(super) fn for_tests(built: BuiltSession, storage: SessionStorage, config: &Config) -> Self {
        let build = test_build(config, storage.cwd());
        Self::for_tests_with(build, built, storage, config)
    }

    /// A runtime around `built`, saved through `storage`, made as `build`
    /// says from the start, in `config`'s mode with the storage's
    /// workspace.
    pub(super) fn for_tests_with(
        build: SessionBuild,
        built: BuiltSession,
        storage: SessionStorage,
        config: &Config,
    ) -> Self {
        let workspace_root = storage.cwd().to_path_buf();
        Self::from_built_for_tests(
            build,
            built,
            storage,
            SessionPermission {
                mode: config.permission_mode,
                writes: Default::default(),
                workspace_root,
            },
            config.expect_conversation_model().auth.clone(),
            config.providers.clone(),
        )
    }

    /// A runtime around `built`, saved through `storage`, running as
    /// `build`'s launch agent with `permission`, `auth` and `providers`, for host
    /// fixtures that script their own session. It has none of a host's MCP
    /// servers or roots.
    pub(in crate::app) fn from_built_for_tests(
        build: SessionBuild,
        built: BuiltSession,
        storage: SessionStorage,
        permission: SessionPermission,
        auth: String,
        providers: crate::config::ProviderConfigs,
    ) -> Self {
        let agent = build.launch.agent.clone();
        Self::new(OpenedSession {
            build,
            built,
            storage,
            agent,
            auth,
            auth_origin: Default::default(),
            host_mcp: Default::default(),
            added_dirs: Default::default(),
            permission,
            credentials: SessionCredentials::Scripted,
            providers,
        })
    }

    /// Where the session is saved, for host tests that make saving fail.
    pub fn saved_path_for_tests(&self) -> std::path::PathBuf {
        self.storage
            .file()
            .expect("a saved session")
            .path()
            .to_owned()
    }

    pub fn enable_host_prompt_for_tests(&mut self, root: &Path) {
        self.built.prompt_template =
            Some(crate::prompt::system_prompt_template_with_home_and_models(
                &[],
                root,
                /*home*/ None,
                crate::prompt::PromptModels {
                    #[cfg(test)]
                    running: &crate::model_identity::PromptModel::from_sdk_identity(
                        &self.built.provider.identity(),
                    ),
                    advisor: None,
                },
            ));
    }

    /// Has its turns run as `bot`'s, as those of a session opened there do,
    /// and gives it surfaces.
    pub async fn answer_as_for_tests(&mut self, bot: rho_bot::BotSession) {
        use crate::tools::{message_channel::chat_bundle, sdk_registry::ToolBundle};
        if let rho_bot::BotSession::Chat(chat) = &bot {
            self.build.host.questions = QuestionSupport::Available;
            let id = self.built.session.id().clone();
            self.built.runtime = rho_sdk::Rho::builder()
                .provider_shared(self.built.provider.clone())
                .tool_shared(chat_bundle(chat.clone()).tools()[0].clone())
                .build()
                .unwrap();
            self.built.session = self
                .built
                .runtime
                .session(SessionOptions::new().id(id))
                .await
                .unwrap();
        }
        self.build.host.bot = Some(bot);
        self.built.tools.set_surfaces_for_tests(Default::default());
    }

    /// The session's live history, for host tests that compare it with what
    /// was saved.
    pub fn history_for_tests(&self) -> Vec<rho_sdk::model::Message> {
        self.built.session.history()
    }

    /// Whether the session keeps its settings with its file rather than
    /// following the config, as it does from its first settings change on.
    pub fn keeps_settings_for_tests(&self) -> bool {
        matches!(self.settings, super::saved_settings::SettingsPolicy::Keep)
    }

    /// Saves `record` as the session's choice for the sessions it starts,
    /// as a rho that wrote it would, then takes back what its file keeps,
    /// as a reopen does.
    pub fn reopen_with_started_sessions_record_for_tests(&mut self, record: &str) {
        self.built.session.advance_revision().unwrap();
        let snapshot = self.durable_snapshot().with_metadata(
            crate::session::child_choice::STARTED_SESSION_DEFAULTS_METADATA,
            record,
        );
        let stored = self.storage.file().expect("a saved session");
        stored.save_snapshot(&snapshot, &[]).unwrap();
        let saved = StartedSessions::saved_in(stored);
        self.restore_child_choice(super::ChildChoice::Own(saved));
    }

    /// Leaves Rho's prompt out, as a channel's session does, which has only
    /// its host's.
    pub fn leave_prompt_out_for_tests(&mut self) {
        self.build.launch.left_out.system_prompt = true;
    }

    /// The session's choice for the sessions it starts as its file keeps
    /// it, byte for byte.
    pub fn saved_started_sessions_record_for_tests(&self) -> Option<String> {
        self.storage
            .file()
            .expect("a saved session")
            .session_metadata(crate::session::child_choice::STARTED_SESSION_DEFAULTS_METADATA)
            .unwrap()
    }
}
