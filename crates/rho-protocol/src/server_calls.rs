//! The requests a service answers once, with nothing sent after: which
//! method a request names, the session it is about, and the [`Service`]
//! handler that answers it. [`crate::server`] decodes each and runs it in
//! its own task.

use std::{future::Future, ops::ControlFlow, pin::Pin};

use serde_json::Value;

use crate::methods::*;
use crate::{
    server::Service,
    server_bot::BotCall,
    server_browser::BrowserCall,
    server_codec::{decode_params, encode_result, unsupported},
    server_control::ControlService as _,
    server_global_files::GlobalFilesCall,
    server_host::{Caller, HostCall, HostService as _},
    server_mcp_status::McpStatusService as _,
    server_mesh::MeshCall,
    server_queue::{QueueCall, QueueService as _},
    server_read::Schedule,
    server_skills::SkillsCall,
    server_sync::SyncCall,
    server_triggers::TriggerCall,
    server_worktrees::WorktreeService as _,
    ErrorCode, RpcError,
};

/// A call's handler, ready to poll. On the heap, so nothing that awaits it
/// grows with the handler.
pub(crate) type Answer<'a> = Pin<Box<dyn Future<Output = Result<Value, RpcError>> + Send + 'a>>;

/// The answer of the future `handler` makes, encoded as `M`'s result.
///
/// Takes a closure so the future is made in this frame, not the caller's. A
/// debug build gives every future a function makes its own room in that
/// function's frame, even one boxed at once, so [`ServiceCall::run`]'s would
/// grow with each handler.
pub(crate) fn answer<'a, M, F>(handler: impl FnOnce() -> F) -> Answer<'a>
where
    M: Method,
    F: Future<Output = Result<M::Result, RpcError>> + Send + 'a,
{
    // Boxed on its own, or a debug build keeps a copy of it on the stack
    // while the block below awaits it.
    let handling = Box::pin(handler());
    Box::pin(async move { encode_result::<M>(&handling.await?) })
}

/// The answer of the future `call` makes, which encodes it itself. Takes a
/// closure for the reason [`answer`] does.
fn boxed<'a, F>(call: impl FnOnce() -> F) -> Answer<'a>
where
    F: Future<Output = Result<Value, RpcError>> + Send + 'a,
{
    Box::pin(call())
}

/// Answers a call with `error`, running no handler.
pub(crate) fn refuse<'a>(error: RpcError) -> Answer<'a> {
    Box::pin(std::future::ready(Err(error)))
}

/// A post-handshake request whose params decoded, waiting for the service.
pub(crate) enum ServiceCall {
    Status,
    Stop,
    Restart,
    Replace(ReplaceParams),
    /// Boxed for `clippy::large_enum_variant`: a query is the largest call.
    NewSession(Box<SessionNewQuery>),
    ForkSession(SessionForkParams),
    PromptSession(SessionPromptQuery),
    PromptSent(SessionPromptSentParams),
    CancelSession(SessionCancelQuery),
    SteerSession(SessionSteerQuery),
    UnsteerSession(SessionUnsteerParams),
    AnswerSession(SessionAnswerQuery),
    AnswerQuestion(SessionAnswerQuestionParams),
    AnswerQuestionByAgent(SessionAnswerQuestionByAgentParams),
    ControlAct(SessionControlActParams),
    HoldSession(SessionHoldParams),
    SurfaceAction(SessionSurfaceActionParams),
    ConfigureSession(SessionConfigureParams),
    InheritStartedSessions(SessionStartedInheritParams),
    SessionMcp(SessionMcpParams),
    SessionMcpCatalog(SessionMcpCatalogParams),
    SessionMcpResource(SessionMcpResourceParams),
    SessionMcpComplete(SessionMcpCompleteParams),
    SessionMcpReload(SessionMcpReloadParams),
    SessionProcesses(SessionProcessesParams),
    ListSessionBackground,
    SessionBackgroundStop(SessionBackgroundStopParams),
    SessionBackgroundHold(SessionBackgroundHoldParams),
    SessionBackgroundEnded(SessionBackgroundEndedParams),
    ListSessionPullRequests(SessionPullRequestListParams),
    ShowSessionPullRequest(SessionPullRequestShowParams),
    LinkSessionPullRequest(SessionPullRequestLinkParams),
    UnlinkSessionPullRequest(SessionPullRequestUnlinkParams),
    InspectSession(SessionInspectParams),
    ReportSession(SessionReportParams),
    SessionTree(SessionTreeParams),
    SessionHistory(SessionHistoryParams),
    SessionToolOutput(SessionToolOutputParams),
    PreviewSessionRewind(SessionRewindPreviewParams),
    RewindSession(SessionRewindParams),
    ReloadSessionHooks(SessionHooksReloadParams),
    RefreshSessionCommands(SessionCommandsRefreshParams),
    ListSessions(SessionListParams),
    ListSessionsDetailed(SessionListParams),
    ListOwnedSessions(SessionOwnedParams),
    SearchSessions(SessionSearchParams),
    SessionEvidence(SessionEvidenceParams),
    RenameSession(SessionRenameParams),
    MarkSession(SessionMarkParams),
    SeeSession(SessionSeenParams),
    DeleteSession(SessionDeleteParams),
    PruneWorktrees(WorktreePruneParams),
    ListWorktrees(WorktreeListParams),
    DeleteWorktrees(WorktreeDeleteParams),
    ListRuntimes(RuntimeListParams),
    ReadLimits(LimitsReadParams, Option<ClientEnvironment>),
    ReadUsageHistory(UsageHistoryReadParams),
    ListProviders(ProviderListParams),
    MonitorGet(MonitorGetParams),
    MonitorValidate(MonitorValidateParams),
    MonitorEnable(MonitorEnableParams),
    GetCliProxyApi(CliProxyApiGetParams),
    SetCliProxyApi(CliProxyApiSetParams),
    SaveAuthKey(AuthKeyParams),
    LogoutAuth(AuthLogoutParams),
    ListAuths(AuthListParams),
    ListMcpServers(McpListParams),
    GetMcpStatus(McpGetParams),
    GetMcpConfig(McpConfigGetParams),
    SetMcpConfig(McpConfigSetParams),
    SetMcpSecret(McpSecretSetParams),
    DeleteMcpSecret(McpSecretDeleteParams),
    ProbeMcpServer(McpProbeParams),
    ListHooks(HooksListParams),
    ReadHooksFile(HooksFileGetParams),
    WriteHooksFile(HooksFileSetParams),
    GetHooksConfig(HooksConfigGetParams),
    SetHooksConfig(HooksConfigSetParams),
    SetHooksTrust(HooksTrustSetParams),
    ListAgents(AgentsListParams),
    SetAgentModel(AgentsModelSetParams),
    ReadAgentFile(AgentsFileGetParams),
    WriteAgentFile(AgentsFileSetParams),
    DeleteAgentFile(AgentsFileDeleteParams),
    ListPlugins(PluginsListParams),
    InstallPlugin(PluginsInstallParams),
    UpdatePlugins(PluginsUpdateParams),
    SetPluginEnabled(PluginsSetEnabledParams),
    RemovePlugin(PluginsRemoveParams),
    CancelLogin(AuthLoginCancelParams),
    CompleteMcpLogin(McpLoginCompleteParams),
    ChooseStore(AuthChooseStoreParams),
    ConfigSchema,
    RegisterConfig(ConfigRegisterParams),
    SetConfig(ConfigSetParams),
    GetConfigTable(ConfigTableGetParams),
    SetConfigTable(ConfigTableSetParams),
    RefreshModels(ModelRefreshParams),
    GlobalFiles(GlobalFilesCall),
    Skills(SkillsCall),
    SharedStart(SharedStartParams),
    SharedStop(SharedStopParams),
    SharedSet(SharedSetQuery),
    SharedOnlyHere(SharedOnlyHereParams),
    SharedFollow(SharedFollowParams),
    Sync(SyncCall),
    Queue(QueueCall),
    Triggers(TriggerCall),
    Bot(BotCall),
    Browser(BrowserCall),
    Mesh(MeshCall),
    Host(HostCall),
}

impl ServiceCall {
    /// Decodes a post-handshake request for the service, or refuses a method
    /// the protocol does not define.
    pub(crate) fn decode(method: &str, params: Option<Value>) -> Result<Self, RpcError> {
        match method {
            method if GlobalFilesCall::handles(method) => {
                GlobalFilesCall::decode(method, params).map(Self::GlobalFiles)
            }
            method if method.starts_with(SkillsCall::PREFIX) => {
                SkillsCall::decode(method, params).map(Self::Skills)
            }
            SHARED_START => decode_params::<SharedStart>(params).map(Self::SharedStart),
            SHARED_STOP => decode_params::<SharedStop>(params).map(Self::SharedStop),
            SHARED_SET => decode_params::<SharedSetQueried>(params).map(Self::SharedSet),
            SHARED_ONLY_HERE => decode_params::<SharedOnlyHere>(params).map(Self::SharedOnlyHere),
            SHARED_FOLLOW => decode_params::<SharedFollow>(params).map(Self::SharedFollow),
            method if method.starts_with(QueueCall::PREFIX) => {
                QueueCall::decode(method, params).map(Self::Queue)
            }
            method if method.starts_with(SyncCall::PREFIX) => {
                SyncCall::decode(method, params).map(Self::Sync)
            }
            method if method.starts_with(TriggerCall::PREFIX) => {
                TriggerCall::decode(method, params).map(Self::Triggers)
            }
            method if method.starts_with(BotCall::PREFIX) => {
                BotCall::decode(method, params).map(Self::Bot)
            }
            method if method.starts_with(BrowserCall::PREFIX) => {
                BrowserCall::decode(method, params).map(Self::Browser)
            }
            method if method.starts_with(MeshCall::PREFIX) => {
                MeshCall::decode(method, params).map(Self::Mesh)
            }
            method if HostCall::handles(method) => HostCall::decode(method, params).map(Self::Host),
            DAEMON_STATUS => decode_params::<Status>(params).map(|StatusParams {}| Self::Status),
            DAEMON_STOP => decode_params::<Stop>(params).map(|StopParams {}| Self::Stop),
            DAEMON_RESTART => {
                decode_params::<Restart>(params).map(|RestartParams {}| Self::Restart)
            }
            DAEMON_REPLACE => decode_params::<Replace>(params).map(Self::Replace),
            SESSION_NEW => decode_params::<SessionNewQueried>(params)
                .map(|query| Self::NewSession(Box::new(query))),
            SESSION_FORK => decode_params::<SessionFork>(params).map(Self::ForkSession),
            SESSION_PROMPT => {
                decode_params::<SessionPromptQueried>(params).map(Self::PromptSession)
            }
            SESSION_PROMPT_SENT => decode_params::<SessionPromptSent>(params).map(Self::PromptSent),
            SESSION_CANCEL => {
                decode_params::<SessionCancelQueried>(params).map(Self::CancelSession)
            }
            SESSION_STEER => decode_params::<SessionSteerQueried>(params).map(Self::SteerSession),
            SESSION_UNSTEER => decode_params::<SessionUnsteer>(params).map(Self::UnsteerSession),
            SESSION_ANSWER => {
                decode_params::<SessionAnswerQueried>(params).map(Self::AnswerSession)
            }
            SESSION_ANSWER_QUESTION => {
                decode_params::<SessionAnswerQuestion>(params).map(Self::AnswerQuestion)
            }
            SESSION_ANSWER_QUESTION_BY_AGENT => {
                decode_params::<SessionAnswerQuestionByAgent>(params)
                    .map(Self::AnswerQuestionByAgent)
            }
            SESSION_CONTROL_ACT => decode_params::<SessionControlAct>(params).map(Self::ControlAct),
            SESSION_HOLD => decode_params::<SessionHold>(params).map(Self::HoldSession),
            SESSION_SURFACE_ACTION => {
                decode_params::<SessionSurfaceAction>(params).map(Self::SurfaceAction)
            }
            SESSION_CONFIGURE => {
                decode_params::<SessionConfigure>(params).map(Self::ConfigureSession)
            }
            SESSION_STARTED_INHERIT => {
                decode_params::<SessionStartedInherit>(params).map(Self::InheritStartedSessions)
            }
            SESSION_MCP => decode_params::<SessionMcp>(params).map(Self::SessionMcp),
            SESSION_MCP_CATALOG => {
                decode_params::<SessionMcpCatalogRead>(params).map(Self::SessionMcpCatalog)
            }
            SESSION_MCP_RESOURCE => {
                decode_params::<SessionMcpResourceRead>(params).map(Self::SessionMcpResource)
            }
            SESSION_MCP_COMPLETE => {
                decode_params::<SessionMcpComplete>(params).map(Self::SessionMcpComplete)
            }
            SESSION_MCP_RELOAD => {
                decode_params::<SessionMcpReload>(params).map(Self::SessionMcpReload)
            }
            SESSION_PROCESSES => {
                decode_params::<SessionProcesses>(params).map(Self::SessionProcesses)
            }
            SESSION_BACKGROUND_LIST => decode_params::<SessionBackgroundList>(params)
                .map(|SessionBackgroundListParams {}| Self::ListSessionBackground),
            SESSION_BACKGROUND_STOP => {
                decode_params::<SessionBackgroundStop>(params).map(Self::SessionBackgroundStop)
            }
            SESSION_BACKGROUND_HOLD => {
                decode_params::<SessionBackgroundHold>(params).map(Self::SessionBackgroundHold)
            }
            SESSION_BACKGROUND_ENDED => {
                decode_params::<SessionBackgroundEnded>(params).map(Self::SessionBackgroundEnded)
            }
            SESSION_PULL_REQUEST_LIST => {
                decode_params::<SessionPullRequestList>(params).map(Self::ListSessionPullRequests)
            }
            SESSION_PULL_REQUEST_SHOW => {
                decode_params::<SessionPullRequestShow>(params).map(Self::ShowSessionPullRequest)
            }
            SESSION_PULL_REQUEST_LINK => {
                decode_params::<SessionPullRequestLink>(params).map(Self::LinkSessionPullRequest)
            }
            SESSION_PULL_REQUEST_UNLINK => decode_params::<SessionPullRequestUnlink>(params)
                .map(Self::UnlinkSessionPullRequest),
            SESSION_INSPECT => decode_params::<SessionInspect>(params).map(Self::InspectSession),
            SESSION_REPORT => decode_params::<SessionReportRead>(params).map(Self::ReportSession),
            SESSION_TREE => decode_params::<SessionTree>(params).map(Self::SessionTree),
            SESSION_HISTORY => decode_params::<SessionHistory>(params).map(Self::SessionHistory),
            SESSION_TOOL_OUTPUT => {
                decode_params::<SessionToolOutput>(params).map(Self::SessionToolOutput)
            }
            SESSION_REWIND_PREVIEW => {
                decode_params::<SessionRewindPreview>(params).map(Self::PreviewSessionRewind)
            }
            SESSION_REWIND => decode_params::<SessionRewind>(params).map(Self::RewindSession),
            SESSION_HOOKS_RELOAD => {
                decode_params::<SessionHooksReload>(params).map(Self::ReloadSessionHooks)
            }
            SESSION_COMMANDS_REFRESH => {
                decode_params::<SessionCommandsRefresh>(params).map(Self::RefreshSessionCommands)
            }
            SESSION_LIST => decode_params::<SessionList>(params).map(Self::ListSessions),
            SESSION_LIST_DETAILED => {
                decode_params::<SessionListDetailed>(params).map(Self::ListSessionsDetailed)
            }
            SESSION_OWNED => decode_params::<SessionOwned>(params).map(Self::ListOwnedSessions),
            SESSION_SEARCH => decode_params::<SessionSearch>(params).map(Self::SearchSessions),
            SESSION_EVIDENCE => {
                decode_params::<SessionEvidenceRead>(params).map(Self::SessionEvidence)
            }
            SESSION_RENAME => decode_params::<SessionRename>(params).map(Self::RenameSession),
            SESSION_MARK => decode_params::<SessionMarkMethod>(params).map(Self::MarkSession),
            SESSION_SEEN => decode_params::<SessionSeenMethod>(params).map(Self::SeeSession),
            SESSION_DELETE => decode_params::<SessionDelete>(params).map(Self::DeleteSession),
            WORKTREE_PRUNE => decode_params::<WorktreePrune>(params).map(Self::PruneWorktrees),
            WORKTREE_LIST => decode_params::<WorktreeList>(params).map(Self::ListWorktrees),
            WORKTREE_DELETE => decode_params::<WorktreeDelete>(params).map(Self::DeleteWorktrees),
            RUNTIME_LIST => decode_params::<RuntimeList>(params).map(Self::ListRuntimes),
            PROVIDER_LIST => decode_params::<ProviderList>(params).map(Self::ListProviders),
            LIMITS_CLIPROXYAPI_GET => decode_params::<MonitorGet>(params)
                .map(Self::MonitorGet)
                .map_err(|_| RpcError::new(ErrorCode::InvalidParams, "invalid monitor request")),
            LIMITS_CLIPROXYAPI_VALIDATE => decode_params::<MonitorValidate>(params)
                .map(Self::MonitorValidate)
                .map_err(|_| RpcError::new(ErrorCode::InvalidParams, "invalid monitor request")),
            LIMITS_CLIPROXYAPI_ENABLE => decode_params::<MonitorEnable>(params)
                .map(Self::MonitorEnable)
                .map_err(|_| RpcError::new(ErrorCode::InvalidParams, "invalid monitor request")),
            AUTH_CLIPROXYAPI_GET => {
                decode_params::<CliProxyApiGet>(params).map(Self::GetCliProxyApi)
            }
            AUTH_CLIPROXYAPI_SET => {
                decode_params::<CliProxyApiSet>(params).map(Self::SetCliProxyApi)
            }
            AUTH_KEY => decode_params::<AuthKey>(params).map(Self::SaveAuthKey),
            AUTH_LOGOUT => decode_params::<AuthLogout>(params).map(Self::LogoutAuth),
            AUTH_LIST => decode_params::<AuthList>(params).map(Self::ListAuths),
            MCP_LIST => decode_params::<McpList>(params).map(Self::ListMcpServers),
            MCP_GET => decode_params::<McpGet>(params).map(Self::GetMcpStatus),
            MCP_CONFIG_GET => decode_params::<McpConfigGet>(params).map(Self::GetMcpConfig),
            MCP_CONFIG_SET => decode_params::<McpConfigSet>(params).map(Self::SetMcpConfig),
            MCP_SECRET_SET => decode_params::<McpSecretSet>(params).map(Self::SetMcpSecret),
            MCP_SECRET_DELETE => {
                decode_params::<McpSecretDelete>(params).map(Self::DeleteMcpSecret)
            }
            MCP_PROBE => decode_params::<McpProbe>(params).map(Self::ProbeMcpServer),
            HOOKS_LIST => decode_params::<HooksList>(params).map(Self::ListHooks),
            HOOKS_FILE_GET => decode_params::<HooksFileGet>(params).map(Self::ReadHooksFile),
            HOOKS_FILE_SET => decode_params::<HooksFileSet>(params).map(Self::WriteHooksFile),
            HOOKS_CONFIG_GET => decode_params::<HooksConfigGet>(params).map(Self::GetHooksConfig),
            HOOKS_CONFIG_SET => decode_params::<HooksConfigSet>(params).map(Self::SetHooksConfig),
            HOOKS_TRUST_SET => decode_params::<HooksTrustSet>(params).map(Self::SetHooksTrust),
            AGENTS_LIST => decode_params::<AgentsList>(params).map(Self::ListAgents),
            AGENTS_MODEL_SET => decode_params::<AgentsModelSet>(params).map(Self::SetAgentModel),
            AGENTS_FILE_GET => decode_params::<AgentsFileGet>(params).map(Self::ReadAgentFile),
            AGENTS_FILE_SET => decode_params::<AgentsFileSet>(params).map(Self::WriteAgentFile),
            AGENTS_FILE_DELETE => {
                decode_params::<AgentsFileDelete>(params).map(Self::DeleteAgentFile)
            }
            PLUGINS_LIST => decode_params::<PluginsList>(params).map(Self::ListPlugins),
            PLUGINS_INSTALL => decode_params::<PluginsInstall>(params).map(Self::InstallPlugin),
            PLUGINS_UPDATE => decode_params::<PluginsUpdate>(params).map(Self::UpdatePlugins),
            PLUGINS_SET_ENABLED => {
                decode_params::<PluginsSetEnabled>(params).map(Self::SetPluginEnabled)
            }
            PLUGINS_REMOVE => decode_params::<PluginsRemove>(params).map(Self::RemovePlugin),
            AUTH_LOGIN_CANCEL => decode_params::<AuthLoginCancel>(params).map(Self::CancelLogin),
            MCP_LOGIN_COMPLETE => {
                decode_params::<McpLoginComplete>(params).map(Self::CompleteMcpLogin)
            }
            AUTH_CHOOSE_STORE => decode_params::<AuthChooseStore>(params).map(Self::ChooseStore),
            CONFIG_SCHEMA => decode_params::<ConfigSchemaMethod>(params)
                .map(|ConfigSchemaParams {}| Self::ConfigSchema),
            CONFIG_REGISTER => decode_params::<ConfigRegister>(params).map(Self::RegisterConfig),
            CONFIG_SET => decode_params::<ConfigSet>(params).map(Self::SetConfig),
            CONFIG_TABLE_GET => decode_params::<ConfigTableGet>(params).map(Self::GetConfigTable),
            CONFIG_TABLE_SET => decode_params::<ConfigTableSet>(params).map(Self::SetConfigTable),
            MODEL_REFRESH => decode_params::<ModelRefresh>(params).map(Self::RefreshModels),
            method => Err(RpcError::new(
                ErrorCode::MethodNotFound,
                format!("unknown method {method}"),
            )),
        }
    }

    /// The session the call is about, whose events published before its
    /// answer the connection sends first.
    pub(crate) fn session(&self) -> Option<&SessionId> {
        match self {
            Self::PromptSession(SessionPromptQuery {
                params: SessionPromptParams { session, .. },
                ..
            })
            | Self::PromptSent(SessionPromptSentParams { session, .. })
            | Self::CancelSession(SessionCancelQuery {
                params: SessionCancelParams { session },
                ..
            })
            | Self::SteerSession(SessionSteerQuery {
                params: SessionSteerParams { session, .. },
                ..
            })
            | Self::UnsteerSession(SessionUnsteerParams { session, .. })
            | Self::AnswerSession(SessionAnswerQuery {
                params: SessionAnswerParams { session, .. },
                ..
            })
            | Self::AnswerQuestion(SessionAnswerQuestionParams { session, .. })
            | Self::AnswerQuestionByAgent(SessionAnswerQuestionByAgentParams { session, .. })
            | Self::HoldSession(SessionHoldParams { session, .. })
            | Self::SurfaceAction(SessionSurfaceActionParams { session, .. })
            | Self::SessionMcp(SessionMcpParams { session, .. })
            | Self::SessionMcpCatalog(SessionMcpCatalogParams { session, .. })
            | Self::SessionMcpResource(SessionMcpResourceParams { session, .. })
            | Self::SessionMcpComplete(SessionMcpCompleteParams { session, .. })
            | Self::SessionMcpReload(SessionMcpReloadParams { session, .. })
            | Self::SessionProcesses(SessionProcessesParams { session, .. })
            | Self::SessionBackgroundStop(SessionBackgroundStopParams { session, .. })
            | Self::SessionBackgroundHold(SessionBackgroundHoldParams { session })
            | Self::SessionBackgroundEnded(SessionBackgroundEndedParams { session, .. })
            | Self::ShowSessionPullRequest(SessionPullRequestShowParams { session, .. })
            | Self::LinkSessionPullRequest(SessionPullRequestLinkParams { session, .. })
            | Self::UnlinkSessionPullRequest(SessionPullRequestUnlinkParams { session, .. })
            | Self::InspectSession(SessionInspectParams { session, .. })
            | Self::ReportSession(SessionReportParams { session, .. })
            | Self::SessionTree(SessionTreeParams { session, .. })
            | Self::SessionHistory(SessionHistoryParams { session, .. })
            | Self::SessionToolOutput(SessionToolOutputParams { session, .. })
            | Self::PreviewSessionRewind(SessionRewindPreviewParams { session, .. })
            | Self::RewindSession(SessionRewindParams { session, .. })
            | Self::ReloadSessionHooks(SessionHooksReloadParams { session, .. })
            | Self::RefreshSessionCommands(SessionCommandsRefreshParams { session, .. })
            | Self::ConfigureSession(SessionConfigureParams { session, .. })
            | Self::InheritStartedSessions(SessionStartedInheritParams { session })
            | Self::RenameSession(SessionRenameParams { session, .. })
            | Self::MarkSession(SessionMarkParams { session, .. }) => Some(session),
            Self::Browser(call) => call.session(),
            Self::Queue(call) => Some(call.session()),
            // Its session, if it names one, may be another machine's.
            Self::Mesh(_) | Self::Host(_) | Self::ControlAct(_) => None,
            Self::Status
            | Self::Stop
            | Self::Restart
            | Self::Replace(_)
            | Self::NewSession(_)
            // Names the session it forks, whose events the fork has no use
            // for.
            | Self::ForkSession(_)
            | Self::ListSessions(_)
            | Self::ListSessionsDetailed(_)
            // Names the session whose children it lists, which it reads
            // from the store, not from the session's events.
            | Self::ListOwnedSessions(_)
            | Self::SearchSessions(_)
            | Self::SessionEvidence(_)
            | Self::DeleteSession(_)
            | Self::ListSessionBackground
            | Self::ListSessionPullRequests(_)
            | Self::PruneWorktrees(_)
            | Self::ListWorktrees(_)
            | Self::DeleteWorktrees(_)
            | Self::ListRuntimes(_)
            | Self::ReadLimits(..)
            | Self::ReadUsageHistory(_)
            | Self::ListProviders(_)
            | Self::MonitorGet(_)
            | Self::MonitorValidate(_)
            | Self::MonitorEnable(_)
            | Self::GetCliProxyApi(_)
            | Self::SetCliProxyApi(_)
            | Self::SaveAuthKey(_)
            | Self::LogoutAuth(_)
            | Self::ListAuths(_)
            | Self::ListMcpServers(_)
            | Self::GetMcpStatus(_)
            | Self::ListHooks(_)
            | Self::ReadHooksFile(_)
            | Self::WriteHooksFile(_)
            | Self::GetHooksConfig(_)
            | Self::SetHooksConfig(_)
            | Self::SetHooksTrust(_)
            | Self::ListAgents(_)
            | Self::SetAgentModel(_)
            | Self::ReadAgentFile(_)
            | Self::WriteAgentFile(_)
            | Self::DeleteAgentFile(_)
            | Self::ListPlugins(_)
            | Self::InstallPlugin(_)
            | Self::UpdatePlugins(_)
            | Self::SetPluginEnabled(_)
            | Self::RemovePlugin(_)
            | Self::CancelLogin(_)
            | Self::CompleteMcpLogin(_)
            | Self::ChooseStore(_)
            | Self::ConfigSchema
            | Self::RegisterConfig(_)
            | Self::SetConfig(_)
            | Self::GetConfigTable(_)
            | Self::SetConfigTable(_)
            | Self::GetMcpConfig(_)
            | Self::SetMcpConfig(_)
            | Self::SetMcpSecret(_)
            | Self::DeleteMcpSecret(_)
            | Self::ProbeMcpServer(_)
            | Self::RefreshModels(_)
            // Tells the change in the job list, not the session's events.
            | Self::SeeSession(_)
            | Self::GlobalFiles(_)
            | Self::Skills(_)
            | Self::SharedStart(_)
            | Self::SharedStop(_)
            | Self::SharedSet(_)
            | Self::SharedOnlyHere(_)
            | Self::SharedFollow(_)
            | Self::Sync(_)
            | Self::Triggers(_)
            | Self::Bot(_) => None,
        }
    }

    /// How the connection runs the call: in the ordered lane, lined up on
    /// the session it takes in turn, or at once in a task of its own.
    pub(crate) fn schedule(&self) -> Schedule {
        match self {
            // Driving a browser for a person: each input after the last.
            Self::Browser(call) if call.drives() => Schedule::Lane,
            Self::Browser(_) => Schedule::OwnTask,
            // Keep child settings in request order without waiting for a turn.
            Self::InheritStartedSessions(_) => Schedule::Lane,
            Self::ConfigureSession(params) if params.change.for_started_sessions() => Schedule::Lane,
            // Behind the changes and turns read before it
            // ([`crate::SessionOrder`]).
            Self::PromptSession(SessionPromptQuery {
                params: SessionPromptParams { session, .. },
                ..
            })
            | Self::ConfigureSession(SessionConfigureParams { session, .. })
            | Self::RewindSession(SessionRewindParams { session, .. }) => {
                Schedule::InTurn(session.clone())
            }
            Self::Status
            | Self::Stop
            | Self::Restart
            | Self::Replace(_)
            | Self::NewSession(_)
            | Self::ForkSession(_)
            // Starts nothing: it reads what an earlier prompt started.
            | Self::PromptSent(_)
            | Self::CancelSession(_)
            // Joins the running turn, not the session's queue.
            | Self::SteerSession(_)
            | Self::UnsteerSession(_)
            | Self::AnswerSession(_)
            | Self::AnswerQuestion(_)
            | Self::AnswerQuestionByAgent(_)
            // Runs a whole action, which may wait on a session's turn.
            | Self::ControlAct(_)
            // Holds input timeouts; queues nothing on the runtime.
            | Self::HoldSession(_)
            | Self::SurfaceAction(_)
            | Self::SessionMcp(_)
            | Self::SessionMcpCatalog(_)
            | Self::SessionMcpResource(_)
            | Self::SessionMcpComplete(_)
            | Self::SessionMcpReload(_)
            | Self::SessionProcesses(_)
            | Self::ListSessionBackground
            | Self::SessionBackgroundStop(_)
            | Self::SessionBackgroundHold(_)
            | Self::SessionBackgroundEnded(_)
            | Self::ListSessionPullRequests(_)
            | Self::ShowSessionPullRequest(_)
            | Self::LinkSessionPullRequest(_)
            | Self::UnlinkSessionPullRequest(_)
            | Self::InspectSession(_)
            | Self::ReportSession(_)
            | Self::SessionTree(_)
            | Self::SessionHistory(_)
            | Self::SessionToolOutput(_)
            // Reads the tree between turns; changes nothing.
            | Self::PreviewSessionRewind(_)
            | Self::ReloadSessionHooks(_)
            // Answers mid-turn, so a prompt can wait on it.
            | Self::RefreshSessionCommands(_)
            | Self::ListSessions(_)
            | Self::ListSessionsDetailed(_)
            | Self::ListOwnedSessions(_)
            | Self::SearchSessions(_)
            | Self::SessionEvidence(_)
            | Self::RenameSession(_)
            | Self::MarkSession(_)
            | Self::SeeSession(_)
            | Self::DeleteSession(_)
            | Self::PruneWorktrees(_)
            | Self::ListWorktrees(_)
            | Self::DeleteWorktrees(_)
            | Self::ListRuntimes(_)
            | Self::ReadLimits(..)
            | Self::ReadUsageHistory(_)
            | Self::ListProviders(_)
            | Self::MonitorGet(_)
            | Self::MonitorValidate(_)
            | Self::MonitorEnable(_)
            | Self::GetCliProxyApi(_)
            | Self::SetCliProxyApi(_)
            | Self::SaveAuthKey(_)
            | Self::LogoutAuth(_)
            | Self::ListAuths(_)
            | Self::ListMcpServers(_)
            | Self::GetMcpStatus(_)
            | Self::GetMcpConfig(_)
            | Self::SetMcpConfig(_)
            | Self::SetMcpSecret(_)
            | Self::DeleteMcpSecret(_)
            | Self::ProbeMcpServer(_)
            | Self::ListHooks(_)
            | Self::ReadHooksFile(_)
            | Self::WriteHooksFile(_)
            | Self::GetHooksConfig(_)
            | Self::SetHooksConfig(_)
            | Self::SetHooksTrust(_)
            | Self::ListAgents(_)
            | Self::SetAgentModel(_)
            | Self::ReadAgentFile(_)
            | Self::WriteAgentFile(_)
            | Self::DeleteAgentFile(_)
            | Self::ListPlugins(_)
            | Self::InstallPlugin(_)
            | Self::UpdatePlugins(_)
            | Self::SetPluginEnabled(_)
            | Self::RemovePlugin(_)
            | Self::CancelLogin(_)
            | Self::CompleteMcpLogin(_)
            | Self::ChooseStore(_)
            | Self::ConfigSchema
            | Self::RegisterConfig(_)
            | Self::SetConfig(_)
            | Self::GetConfigTable(_)
            | Self::SetConfigTable(_)
            | Self::RefreshModels(_)
            | Self::GlobalFiles(_)
            | Self::Skills(_)
            | Self::SharedStart(_)
            | Self::SharedStop(_)
            | Self::SharedSet(_)
            | Self::SharedOnlyHere(_)
            | Self::SharedFollow(_)
            | Self::Sync(_)
            | Self::Queue(_)
            | Self::Triggers(_)
            | Self::Bot(_)
            | Self::Mesh(_) => Schedule::OwnTask,
            Self::Host(call) if call.in_place() => Schedule::InPlace,
            Self::Host(_) => Schedule::OwnTask,
        }
    }

    /// The [`Answer`] to the call, which `caller` made. Its handler runs once
    /// that is polled.
    ///
    /// Not an `async fn`: in a debug build, one that awaited every handler
    /// would keep room on the stack for all of them under whichever one runs.
    pub(crate) fn run<'a, Svc: Service>(self, service: &'a Svc, caller: &'a Caller) -> Answer<'a> {
        // A linked machine's call runs as `LinkedService` decides, or is
        // refused, unless it only reads.
        let call = match caller.bridge_peer() {
            Some(peer) => match self.run_linked(service.host().linked(), peer) {
                ControlFlow::Break(answer) => return answer,
                ControlFlow::Continue(read) => read,
            },
            None => self,
        };
        match call {
            Self::Status => answer::<StatusAnswered, _>(|| async move {
                let mut answer = service.answer_status().await;
                answer.identity = answer.identity.or_else(|| service.identity());
                Ok(answer)
            }),
            Self::Stop => answer::<Stop, _>(|| async move {
                service.stop().await;
                Ok(StopResponse {})
            }),
            Self::Restart => answer::<Restart, _>(|| async move {
                service.host().restart_asked(caller);
                service.restart().await;
                Ok(RestartResponse {})
            }),
            Self::Replace(params) => answer::<Replace, _>(|| service.replace(params)),
            Self::NewSession(query) => {
                answer::<SessionNew, _>(|| service.new_session_query(*query))
            }
            Self::ForkSession(params) => answer::<SessionFork, _>(|| service.fork_session(params)),
            Self::PromptSession(mut query) => {
                query.frontend = caller.frontend;
                query.role = caller.role;
                answer::<SessionPromptAnswered, _>(|| service.answer_prompt_query(query))
            }
            Self::PromptSent(params) => {
                answer::<SessionPromptSent, _>(|| service.prompt_sent(params))
            }
            Self::CancelSession(SessionCancelQuery { params, turn }) => match turn {
                Some(turn) => {
                    answer::<SessionCancel, _>(|| service.host().queue().stop_turn(params, turn))
                }
                None => answer::<SessionCancel, _>(|| service.cancel_session(params)),
            },
            Self::SteerSession(mut query) => {
                query.role = caller.role;
                answer::<SessionSteer, _>(|| service.steer_session_query(query))
            }
            Self::UnsteerSession(params) => {
                answer::<SessionUnsteer, _>(|| service.unsteer_session(params))
            }
            Self::AnswerSession(query) => {
                answer::<SessionAnswer, _>(|| service.answer_session_query(query))
            }
            Self::AnswerQuestion(params) => {
                answer::<SessionAnswerQuestion, _>(|| service.answer_question(params))
            }
            Self::AnswerQuestionByAgent(params) => {
                answer::<SessionAnswerQuestionByAgent, _>(|| {
                    service.answer_question_by_agent(params)
                })
            }
            Self::ControlAct(params) => {
                answer::<SessionControlAct, _>(|| service.host().control().act(params))
            }
            Self::SurfaceAction(params) => {
                answer::<SessionSurfaceAction, _>(|| service.surface_action(params))
            }
            Self::HoldSession(params) => answer::<SessionHold, _>(|| service.hold_session(params)),
            Self::ConfigureSession(params) => {
                answer::<SessionConfigure, _>(|| service.configure_session(params))
            }
            Self::InheritStartedSessions(params) => {
                answer::<SessionStartedInherit, _>(|| service.inherit_started_sessions(params))
            }
            Self::SessionMcp(params) => {
                answer::<SessionMcpAnswered, _>(|| service.answer_session_mcp(params))
            }
            Self::SessionMcpCatalog(params) => {
                answer::<SessionMcpCatalogRead, _>(|| service.session_mcp_catalog(params))
            }
            Self::SessionMcpResource(params) => {
                answer::<SessionMcpResourceRead, _>(|| service.session_mcp_resource(params))
            }
            Self::SessionMcpComplete(params) => {
                answer::<SessionMcpComplete, _>(|| service.session_mcp_complete(params))
            }
            Self::SessionMcpReload(params) => {
                answer::<SessionMcpReloadAnswered, _>(|| service.answer_session_mcp_reload(params))
            }
            Self::SessionProcesses(params) => {
                answer::<SessionProcesses, _>(|| service.session_processes(params))
            }
            Self::ListSessionBackground => answer::<SessionBackgroundListAnswered, _>(|| {
                service.answer_session_background_list()
            }),
            Self::SessionBackgroundStop(params) => {
                answer::<SessionBackgroundStop, _>(|| service.session_background_stop(params))
            }
            Self::SessionBackgroundHold(params) => {
                answer::<SessionBackgroundHold, _>(|| service.session_background_hold(params))
            }
            Self::SessionBackgroundEnded(params) => {
                answer::<SessionBackgroundEnded, _>(|| service.session_background_ended(params))
            }
            Self::ListSessionPullRequests(params) => {
                answer::<SessionPullRequestList, _>(|| service.list_session_pull_requests(params))
            }
            Self::ShowSessionPullRequest(params) => {
                answer::<SessionPullRequestShow, _>(|| service.show_session_pull_request(params))
            }
            Self::LinkSessionPullRequest(params) => {
                answer::<SessionPullRequestLink, _>(|| service.link_session_pull_request(params))
            }
            Self::UnlinkSessionPullRequest(params) => answer::<SessionPullRequestUnlink, _>(|| {
                service.unlink_session_pull_request(params)
            }),
            Self::InspectSession(params) => {
                answer::<SessionInspect, _>(|| service.inspect_session(params))
            }
            Self::ReportSession(params) => {
                answer::<SessionReportRead, _>(|| service.report_session(params))
            }
            Self::SessionTree(params) => answer::<SessionTree, _>(|| service.session_tree(params)),
            Self::SessionHistory(params) => {
                answer::<SessionHistory, _>(|| service.session_history(params))
            }
            Self::SessionToolOutput(params) => {
                answer::<SessionToolOutput, _>(|| service.session_tool_output(params))
            }
            Self::PreviewSessionRewind(params) => {
                answer::<SessionRewindPreview, _>(|| service.preview_session_rewind(params))
            }
            Self::RewindSession(params) => {
                answer::<SessionRewind, _>(|| service.rewind_session(params))
            }
            Self::ReloadSessionHooks(params) => {
                answer::<SessionHooksReload, _>(|| service.reload_session_hooks(params))
            }
            Self::RefreshSessionCommands(params) => {
                answer::<SessionCommandsRefresh, _>(|| service.refresh_session_commands(params))
            }
            Self::ListSessions(params) => {
                answer::<SessionList, _>(|| service.list_sessions(params))
            }
            Self::ListSessionsDetailed(params) => {
                answer::<SessionListDetailed, _>(|| service.list_sessions_detailed(params))
            }
            Self::ListOwnedSessions(params) => {
                answer::<SessionOwned, _>(|| service.list_owned_sessions(params))
            }
            Self::SearchSessions(params) => {
                answer::<SessionSearch, _>(|| service.search_sessions(params))
            }
            // A linked machine's goes to `LinkedService` instead.
            Self::SessionEvidence(_) => {
                answer::<SessionEvidenceRead, _>(|| unsupported(SESSION_EVIDENCE))
            }
            Self::RenameSession(params) => {
                answer::<SessionRename, _>(|| service.rename_session(params))
            }
            Self::MarkSession(params) => {
                answer::<SessionMarkMethod, _>(|| service.mark_session(params))
            }
            Self::SeeSession(params) => {
                answer::<SessionSeenMethod, _>(|| service.see_session(params))
            }
            Self::DeleteSession(params) => {
                answer::<SessionDelete, _>(|| service.delete_session(params))
            }
            Self::PruneWorktrees(params) => {
                answer::<WorktreePrune, _>(|| service.prune_worktrees(params))
            }
            Self::ListWorktrees(params) => {
                answer::<WorktreeList, _>(|| service.host().worktrees().list(params))
            }
            Self::DeleteWorktrees(params) => {
                answer::<WorktreeDelete, _>(|| service.host().worktrees().delete(params))
            }
            Self::ListRuntimes(params) => {
                answer::<RuntimeList, _>(|| service.list_runtimes(params))
            }
            Self::ReadUsageHistory(params) => {
                answer::<UsageHistoryRead, _>(|| service.read_usage_history(params))
            }
            Self::ReadLimits(params, _) if caller.bridge_device().is_some() => {
                if params.scope != LimitsScope::Stored {
                    return refuse(RpcError::new(
                        ErrorCode::LocalOnly,
                        "only stored limits are available to devices",
                    ));
                }
                answer::<LimitsRead, _>(|| service.read_device_limits(params.refresh))
            }
            Self::ReadLimits(params, models) => {
                answer::<LimitsRead, _>(|| service.read_limits(params, models))
            }
            Self::ListProviders(params) => {
                answer::<ProviderList, _>(|| service.list_providers(params))
            }
            Self::MonitorGet(params) => {
                answer::<MonitorGet, _>(|| service.get_monitor(caller.connection, params))
            }
            Self::MonitorValidate(params) => {
                answer::<MonitorValidate, _>(|| service.validate_monitor(caller.connection, params))
            }
            Self::MonitorEnable(params) => {
                answer::<MonitorEnable, _>(|| service.enable_monitor(caller.connection, params))
            }
            Self::GetCliProxyApi(params) => {
                answer::<CliProxyApiGet, _>(|| service.get_cliproxyapi(params))
            }
            Self::SetCliProxyApi(params) => {
                answer::<CliProxyApiSet, _>(|| service.set_cliproxyapi(params))
            }
            Self::SaveAuthKey(params) => answer::<AuthKey, _>(|| service.save_auth_key(params)),
            Self::LogoutAuth(params) => answer::<AuthLogout, _>(|| service.logout_auth(params)),
            Self::ListAuths(params) => answer::<AuthList, _>(|| service.list_auths(params)),
            Self::ListMcpServers(params) => {
                answer::<McpList, _>(|| service.list_mcp_servers(params))
            }
            Self::GetMcpStatus(params) => {
                answer::<McpGet, _>(|| service.host().mcp_status().get(params))
            }
            Self::ListHooks(params) => answer::<HooksList, _>(|| service.list_hooks(params)),
            Self::ReadHooksFile(params) => {
                answer::<HooksFileGet, _>(|| service.read_hooks_file(params))
            }
            Self::WriteHooksFile(params) => {
                answer::<HooksFileSet, _>(|| service.write_hooks_file(params))
            }
            Self::GetHooksConfig(params) => {
                answer::<HooksConfigGet, _>(|| service.read_hooks_config(params))
            }
            Self::SetHooksConfig(params) => {
                answer::<HooksConfigSet, _>(|| service.write_hooks_config(params))
            }
            Self::SetHooksTrust(params) => {
                answer::<HooksTrustSet, _>(|| service.set_hooks_trust(params))
            }
            Self::ListAgents(params) => answer::<AgentsList, _>(|| service.list_agents(params)),
            Self::SetAgentModel(params) => {
                answer::<AgentsModelSet, _>(|| service.set_agent_model(params))
            }
            Self::ReadAgentFile(params) => {
                answer::<AgentsFileGet, _>(|| service.read_agent_file(params))
            }
            Self::WriteAgentFile(params) => {
                answer::<AgentsFileSet, _>(|| service.write_agent_file(params))
            }
            Self::DeleteAgentFile(params) => {
                answer::<AgentsFileDelete, _>(|| service.delete_agent_file(params))
            }
            Self::ListPlugins(params) => answer::<PluginsList, _>(|| service.list_plugins(params)),
            Self::InstallPlugin(params) => {
                answer::<PluginsInstall, _>(|| service.install_plugin(params))
            }
            Self::UpdatePlugins(params) => {
                answer::<PluginsUpdate, _>(|| service.update_plugins(params))
            }
            Self::SetPluginEnabled(params) => {
                answer::<PluginsSetEnabled, _>(|| service.set_plugin_enabled(params))
            }
            Self::RemovePlugin(params) => {
                answer::<PluginsRemove, _>(|| service.remove_plugin(params))
            }
            Self::CancelLogin(params) => {
                answer::<AuthLoginCancel, _>(|| service.cancel_login(params))
            }
            Self::CompleteMcpLogin(params) => {
                answer::<McpLoginComplete, _>(|| service.complete_mcp_login(params))
            }
            Self::ChooseStore(params) => {
                answer::<AuthChooseStore, _>(|| service.choose_store(params))
            }
            Self::ConfigSchema => {
                answer::<ConfigSchemaAnswered, _>(|| service.answer_config_schema())
            }
            Self::RegisterConfig(params) => {
                answer::<ConfigRegister, _>(|| service.register_config(params))
            }
            Self::SetConfig(params) => answer::<ConfigSet, _>(|| service.set_config(params)),
            Self::GetMcpConfig(params) => {
                answer::<McpConfigGet, _>(|| service.mcp_config_get(params))
            }
            Self::SetMcpConfig(params) => {
                answer::<McpConfigSet, _>(|| service.mcp_config_set(params))
            }
            Self::SetMcpSecret(params) => {
                answer::<McpSecretSet, _>(|| service.mcp_secret_set(params))
            }
            Self::DeleteMcpSecret(params) => {
                answer::<McpSecretDelete, _>(|| service.mcp_secret_delete(params))
            }
            Self::ProbeMcpServer(params) => answer::<McpProbe, _>(|| service.mcp_probe(params)),
            Self::GetConfigTable(params) => {
                answer::<ConfigTableGet, _>(|| service.get_config_table(params))
            }
            Self::SetConfigTable(params) => {
                answer::<ConfigTableSet, _>(|| service.set_config_table(params))
            }
            Self::RefreshModels(params) => {
                answer::<ModelRefresh, _>(|| service.refresh_models(params))
            }
            Self::GlobalFiles(call) => call.run(service),
            Self::Skills(call) => call.run(service),
            Self::SharedStart(params) => answer::<SharedStart, _>(|| service.shared_start(params)),
            Self::SharedStop(params) => answer::<SharedStop, _>(|| service.shared_stop(params)),
            Self::SharedSet(query) => answer::<SharedSet, _>(|| service.shared_set_query(query)),
            Self::SharedOnlyHere(params) => {
                answer::<SharedOnlyHere, _>(|| service.shared_only_here(params))
            }
            Self::SharedFollow(params) => {
                answer::<SharedFollow, _>(|| service.shared_follow(params))
            }
            Self::Sync(call) => call.run(service),
            Self::Triggers(call) => call.run(service.host().triggers()),
            Self::Queue(call) => call.run(service.host().queue(), caller),
            Self::Bot(call) => call.run(service.host().bot()),
            Self::Mesh(call) => boxed(|| call.run(service.host().mesh(), caller.clone())),
            Self::Browser(call) => boxed(|| call.run(service, caller.connection)),
            Self::Host(call) => boxed(|| call.run(service.host(), caller.clone())),
        }
    }
}

#[cfg(test)]
#[path = "server_calls_tests.rs"]
mod tests;
