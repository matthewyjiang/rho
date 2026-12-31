//! Shared startup path for non-interactive Rho sessions.
//!
//! Automation runs and ACP sessions both need the same assembly: provider,
//! workspace, tools and prompt, approval wiring, hooks, runtime, and session.
//! They differ only in the tool and prompt deltas, the approval recipe, and the
//! session options, so those arrive as call-site policy.

use std::{
    borrow::Cow,
    num::NonZeroUsize,
    path::{Path, PathBuf},
    sync::Arc,
};

use rho_providers::{
    auth::provider_credentials::ApplicationCredentialSource,
    model::ModelError,
    providers::{build_automation_provider, build_sdk_provider_with_source, UnavailableProvider},
};
use rho_sdk::{
    model::ModelIdentity, provider::ModelProvider, ApprovalRequestReceiver, ApprovalSession,
    Session, SessionOptions,
};

use super::{
    agent_binding::BoundAgent,
    next_system_prompt::NextSystemPrompt,
    policy::AppPolicy,
    runtime_builder::{
        build_runtime_with_max_steps, configured_context_window, RuntimeBuildOptions,
    },
    tools_prompt::{
        assemble_tools_and_prompt, ModelSettles, ToolsAndPrompt, ToolsAndPromptOptions,
    },
};
use crate::{
    config::Config,
    diagnostics::RuntimeDiagnostics,
    permission_policy::{tool_workspace, SessionWriteLog},
    sdk_config::SdkBootstrapOptions,
    tools::sdk_registry::AppToolSet,
};

/// Everything a caller must supply to assemble a session, including the three
/// policy hooks that differ between callers.
pub(super) struct SessionAssemblyOptions<'a, ExtendTools, Approval, Options> {
    pub session_host: crate::tools::sdk_registry::SessionHost,
    pub model_settles: ModelSettles,
    pub config: &'a Config,
    pub config_path: PathBuf,
    pub cwd: &'a Path,
    pub no_system_prompt: bool,
    pub no_tools: bool,
    pub questionnaire_enabled: bool,
    /// The session's A2UI surfaces, when its host's clients draw them.
    pub(crate) surfaces: Option<crate::tools::ui::SurfaceHost>,
    /// The session's side of the daemon's pull request service.
    pub(crate) pull_requests: Option<rho_pull_requests::PullRequestInbox>,
    /// The session's side of the daemon's triggers.
    pub(crate) triggers: Option<crate::app::triggers::TriggerInbox>,
    /// The session's way to the daemon's browser.
    pub(crate) browser: Option<crate::browser::SessionBrowser>,
    pub mcp_elicitation: crate::tools::mcp::McpElicitationSupport,
    pub(crate) session_secret_asks: crate::tools::request_secret::SessionSecretAsks,
    pub tool_source_attach: super::tools_prompt::ToolSourceAttach,
    pub tool_source_load: super::tools_prompt::ToolSourceLoad,
    /// Whether the session starts its workspace's hooks.
    pub hook_start: HookStart,
    /// Whether the session must sign in to its model.
    pub sign_in: SignIn,
    /// Whose model the session runs on.
    pub model_owner: ModelOwner,
    pub mcp_authorization: crate::tools::mcp::McpAuthorizationMode,
    pub diagnostics: &'a RuntimeDiagnostics,
    pub agent: &'a BoundAgent,
    pub max_steps: Option<NonZeroUsize>,
    pub usage_purpose: &'static str,
    pub usage_parent_session_id: Option<rho_sdk::SessionId>,
    pub hook_host_labels: rho_sdk::hooks::HookHostLabels,
    /// Directories added to the workspace scope beyond `cwd`.
    pub added_dirs: &'a crate::added_dirs::AddedDirs,
    /// The environment the session's children see.
    pub environment: crate::session_environment::SessionEnvironment,
    /// Where delegated agents take capacity, and who else hears of them.
    pub subagent_pool: crate::app::subagent_pool::SubagentPool,
    /// Whether `process start` offers `keep_warm`: only under a host that
    /// runs a cache warmer.
    pub process_keep_warm: crate::tools::process::KeepWarmOffer,
    /// What each model request waits on before it is sent; `None` sends
    /// them at once.
    pub model_requests: Option<Arc<dyn rho_sdk::ModelRequestGate>>,
    /// The bot channel the session answers in, which decides what it may do.
    pub channel: Option<rho_bot::ChannelSession>,
    /// Adds caller-owned tools after shared assembly.
    pub extend_tools: ExtendTools,
    /// Host instructions retained across model-specific behavioral replacement.
    pub system_prompt_suffix: Option<&'a str>,
    /// The instructions the session's host gives its model, if any.
    pub host_prompt: Option<&'a crate::prompt::HostPrompt>,
    /// Builds the approval wiring for this caller's permission story.
    pub approval: Approval,
    /// Chooses the session options once the provider is known.
    pub session_options: Options,
}

/// Whether an assembled session must sign in to its model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignIn {
    /// Assembly fails when the model's credential is missing.
    Required,
    /// The session may open without it, when it is only read or its client
    /// signs in later: a model that cannot be signed in to is stood in for
    /// by one that fails every request.
    Optional,
}

/// Whose model an assembled session runs on, which decides what answers its
/// requests under the automation test fixture. Release builds have no
/// fixture, so there both build the configured model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ModelOwner {
    /// A session a host runs: the automation fixture stands in for its
    /// model when a test sets one.
    Host,
    /// An internal agent's own session, such as the title agent's: always
    /// the configured model, so a test's fixture answers only the turns of
    /// the session it scripts.
    InternalAgent,
}

/// Whether an assembled session starts its workspace's hooks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum HookStart {
    /// Starts them, so they hear the session's events from its start.
    Start,
    /// Starts the blocking `before_tool_use` hooks alone: the session is
    /// Rho's own bookkeeping, such as the title agent's, so its tool calls
    /// obey the user's denials and no observational hook hears of it.
    Gate,
    /// Starts none: the session is only read, so nothing of it runs.
    Skip,
}

/// Inputs an approval recipe needs; all are produced during assembly.
pub struct ApprovalInputs {
    pub config: Config,
    pub workspace_root: PathBuf,
    pub usage_recording: rho_sdk::ProviderRequestUsageRecording,
    pub session_writes: SessionWriteLog,
    /// The session's credentials, which Auto's classifier signs in with.
    pub credentials: Arc<dyn rho_providers::credentials::CredentialStore>,
    /// The session's secrets, whose names Auto's classifier reads.
    pub secrets: crate::session_environment::SecretsView,
}

/// Approval wiring for one session: the handler the runtime enforces and, for
/// hosts that answer prompts themselves, the receiving end of the channel.
pub struct SessionApproval {
    pub session: Option<ApprovalSession>,
    pub receiver: Option<ApprovalRequestReceiver>,
}

/// A live session plus the pieces its owner must shut down.
pub(super) struct BuiltSession {
    pub runtime: rho_sdk::Rho,
    pub session: Session,
    pub provider: Arc<dyn ModelProvider>,
    pub tools: AppToolSet,
    pub hooks: Option<crate::hooks::HookPipeline>,
    pub approval_receiver: Option<ApprovalRequestReceiver>,
    pub prompt_template: Option<crate::prompt::ModelPromptTemplate>,
    pub prompt: super::active_prompt::ActivePrompt,
    /// Shared with every compactor the session builds.
    pub next_prompt: NextSystemPrompt,
    pub diagnostics: RuntimeDiagnostics,
    /// The tool sources still loading, when the session defers them.
    pub tool_sources: Option<super::tool_sources::PendingToolSources>,
    /// Whether `provider` was built from the model's credentials.
    pub provider_credentials: ProviderCredentials,
}

/// Whether an assembled session's provider was built from its model's
/// credentials, or stands in for one that could not be ([`SignIn::Optional`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ProviderCredentials {
    Found,
    Missing,
}

impl BuiltSession {
    /// Shuts the runtime down first so in-flight work stops before the hook
    /// pipeline drains and the tool hosts close.
    pub(super) async fn teardown(self) {
        let Self {
            runtime,
            session,
            tools,
            hooks,
            ..
        } = self;
        runtime.shutdown();
        drop(session);
        drop(runtime);
        teardown_startup(hooks, tools).await;
    }
}

/// Releases the pieces that exist when startup fails before a session does.
async fn teardown_startup(hooks: Option<crate::hooks::HookPipeline>, tools: AppToolSet) {
    if let Some(hooks) = hooks {
        hooks.shutdown(crate::hooks::DRAIN_GRACE).await;
    }
    tools.shutdown().await;
}

/// An assembled session and the workspace root it resolved to.
pub(super) struct SessionAssembly {
    pub built: BuiltSession,
    pub workspace_root: PathBuf,
    /// Write grants the session's policy remembers. A host that later swaps
    /// the permission mode carries or drops these with the new mode.
    pub session_writes: SessionWriteLog,
}

pub(super) async fn assemble_session<ExtendTools, Approval, Options>(
    options: SessionAssemblyOptions<'_, ExtendTools, Approval, Options>,
) -> anyhow::Result<SessionAssembly>
where
    ExtendTools: FnOnce(AppToolSet) -> AppToolSet,
    Approval: FnOnce(ApprovalInputs) -> anyhow::Result<SessionApproval>,
    Options: FnOnce(Arc<dyn ModelProvider>) -> anyhow::Result<SessionOptions>,
{
    let SessionAssemblyOptions {
        session_host,
        config,
        config_path,
        cwd,
        no_system_prompt,
        no_tools,
        questionnaire_enabled,
        surfaces,
        pull_requests,
        triggers,
        browser,
        mcp_elicitation,
        session_secret_asks,
        tool_source_attach,
        tool_source_load,
        hook_start,
        sign_in,
        model_owner,
        mcp_authorization,
        diagnostics,
        agent,
        max_steps,
        usage_purpose,
        usage_parent_session_id,
        hook_host_labels,
        added_dirs,
        environment,
        subagent_pool,
        process_keep_warm,
        model_requests,
        channel,
        extend_tools,
        system_prompt_suffix,
        host_prompt,
        approval,
        session_options,
        model_settles,
    } = options;
    // A host logged in through its endpoint (Ollama) and not logged in is
    // missing its credential like a provider without a key.
    let (login_config, missing_login) =
        match super::endpoint_login::with_disk_login(config, &config_path) {
            Ok(login_config) => (login_config, None),
            Err(error) => match (error.downcast::<ModelError>(), sign_in) {
                (Ok(missing), SignIn::Optional) => (Cow::Borrowed(config), Some(missing)),
                (Ok(missing), SignIn::Required) => return Err(missing.into()),
                (Err(error), _) => return Err(error),
            },
        };
    // from_config already scopes custom-provider resolution. Do not hold a
    // thread-local overlay across the catalog await: Tokio may resume on
    // another worker and Drop would pop the wrong stack.
    let chosen = login_config.require_conversation_model()?;
    let sdk_options = SdkBootstrapOptions::from_config(&login_config, cwd)?;
    let credentials = ApplicationCredentialSource::new(environment.credentials());
    let built = match missing_login {
        Some(missing) => Err(missing),
        None => {
            // Automation and ACP normally skip the catalog fetch, but
            // catalog-constructed providers need the hydrate before build; a
            // no-op for the rest.
            sdk_options.provider.ensure_catalog_for_construction().await;
            // Scoped again for the build alone, which is synchronous: the
            // credential lookup resolves the provider by name, and a custom
            // one need not be in the process-wide set.
            let providers = login_config.providers.clone();
            let options = sdk_options.provider;
            rho_other_agents::read_worker::read_off_workers(move || {
                let _scope = providers
                    .thread_scope()
                    .map_err(|error| ModelError::InvalidResponse(error.to_string()))?;
                match model_owner {
                    ModelOwner::Host => build_automation_provider(options, &credentials),
                    ModelOwner::InternalAgent => {
                        build_sdk_provider_with_source(options, &credentials)
                    }
                }
            })
            .await
            .map_err(ModelError::from)
            .flatten()
        }
    };
    let (provider, provider_credentials) = match (built, sign_in) {
        (Ok(provider), _) => (provider, ProviderCredentials::Found),
        (Err(error), SignIn::Required) => return Err(error.into()),
        (Err(error), SignIn::Optional) => (
            Arc::new(UnavailableProvider::standing_in_for(
                ModelIdentity::new(&chosen.provider, "unavailable", &chosen.model),
                error,
            )) as Arc<dyn ModelProvider>,
            ProviderCredentials::Missing,
        ),
    };
    let live_provider = Arc::clone(&provider);
    let workspace_root = sdk_options.workspace.root.clone();
    let workspace = tool_workspace(
        config.permission_mode,
        sdk_options.workspace.build_workspace(added_dirs)?,
    );
    let ToolsAndPrompt {
        tools: tool_set,
        prompt,
        prompt_template,
        pending_tool_sources,
    } = assemble_tools_and_prompt(ToolsAndPromptOptions {
        session_host,
        model_settles,
        config,
        config_path,
        cwd,
        no_system_prompt,
        no_tools,
        questionnaire_enabled,
        surfaces,
        pull_requests,
        triggers,
        browser,
        mcp_elicitation,
        session_secret_asks,
        tool_source_attach,
        mcp_authorization,
        await_catalog_names: false,
        defer_tool_sources: match tool_source_load {
            super::tools_prompt::ToolSourceLoad::Inline => false,
            super::tools_prompt::ToolSourceLoad::Deferred => true,
        },
        diagnostics,
        agent,
        added_dirs,
        process_keep_warm,
        environment: environment.clone(),
        subagent_pool,
        host_prompt,
        system_prompt_suffix,
    })
    .await?;
    // Wrapped at once, so a failure below stops the load as it drops.
    let tool_sources = pending_tool_sources.map(super::tool_sources::PendingToolSources::Loading);
    let tool_set = extend_tools(tool_set);
    let instructions = match &prompt.system {
        rho_sdk::SystemPrompt::Custom(text) => Some(text.clone()),
        _ => None,
    };
    // A host's instructions may differ from those the session saved with.
    let rendered_now = prompt_template.is_some() || host_prompt.is_some();

    let context_window = configured_context_window(config);
    let compaction = sdk_options.runtime.compaction.clone();
    diagnostics.update_compaction_config(&compaction);
    let usage_recording = session_host.ledger.recording().await;
    let session_writes = SessionWriteLog::default();
    let SessionApproval {
        session: approval_session,
        receiver: approval_receiver,
    } = approval(ApprovalInputs {
        config: config.clone(),
        workspace_root: workspace_root.clone(),
        usage_recording: usage_recording.clone(),
        session_writes: session_writes.clone(),
        credentials: environment.credentials(),
        secrets: environment.secrets_view(),
    })?;
    let search_path = environment.current().path();
    let hooks = match hook_start {
        HookStart::Start => crate::hooks::start_for_cwd(&workspace_root, environment),
        HookStart::Gate => crate::hooks::start_gate_for_cwd(&workspace_root, environment),
        HookStart::Skip => Ok(None),
    };
    let hooks = match hooks {
        Ok(hooks) => hooks,
        Err(error) => {
            teardown_startup(None, tool_set).await;
            return Err(error.into());
        }
    };
    if let Some(hooks) = hooks.as_ref() {
        diagnostics.attach_hooks(hooks);
    }
    let session_options = match session_options(provider.clone()) {
        Ok(options) => options,
        Err(error) => {
            teardown_startup(hooks, tool_set).await;
            return Err(error);
        }
    };
    let next_prompt = NextSystemPrompt::default();
    let startup_result: anyhow::Result<_> = async {
        let runtime = build_runtime_with_max_steps(
            RuntimeBuildOptions {
                provider: Arc::clone(&provider),
                tools: &tool_set,
                workspace,
                workspace_policy: AppPolicy::for_mode(
                    config.permission_mode,
                    session_writes.clone(),
                    search_path,
                    channel.as_ref(),
                ),
                approval_session,
                system_prompt: prompt.system.clone(),
                reasoning: sdk_options.runtime.reasoning,
                service_tier: sdk_options.runtime.service_tier,
                provider_max_retries: config.provider_max_retries,
                compaction,
                context_window,
                usage_purpose,
                usage_parent_session_id,
                usage_recording,
                hook_host_labels,
                hooks: hooks.as_ref(),
                diagnostics: diagnostics.clone(),
                recall: tool_set.recall_store(),
                next_prompt: next_prompt.clone(),
                model_requests,
            },
            max_steps,
        )?;
        let session = match runtime.session(session_options).await {
            Ok(session) => session,
            Err(error) => {
                runtime.shutdown();
                return Err(error.into());
            }
        };
        // One another runtime ran from its first turn on was saved without
        // any: that runtime keeps its agent's instructions itself.
        let leads = matches!(
            session.history().first(),
            Some(rho_sdk::model::Message::System(_))
        );
        if let Some(text) = instructions.filter(|_| rendered_now || !leads) {
            if let Err(error) = super::conversation_switch::replace_system_prompt(&session, &text) {
                runtime.shutdown();
                return Err(error.into());
            }
        }
        anyhow::Ok((runtime, session))
    }
    .await;
    let (runtime, session) = match startup_result {
        Ok(startup) => startup,
        Err(error) => {
            teardown_startup(hooks, tool_set).await;
            return Err(error);
        }
    };
    tool_set.bind_session_search(session.id().as_str());
    let snapshot = session.snapshot();
    tool_set.todo_state().restore(&snapshot);
    if let Some(advisor) = tool_set.advisor() {
        advisor.bind_session(session.clone());
    }
    // Host suffixes are appended after tool assembly. Reinstall the complete
    // prompt so the advisor sees the same retained host instructions.
    prompt.install(diagnostics, tool_set.advisor());
    Ok(SessionAssembly {
        built: BuiltSession {
            runtime,
            session,
            provider: live_provider,
            tools: tool_set,
            hooks,
            approval_receiver,
            prompt_template,
            prompt,
            next_prompt,
            diagnostics: diagnostics.clone(),
            tool_sources,
            provider_credentials,
        },
        workspace_root,
        session_writes,
    })
}
