//! The requests a service answers once, with nothing sent after: which
//! method a request names, the session it is about, and the [`Service`]
//! handler that answers it. [`crate::server`] decodes each and runs it in
//! its own task.

use std::ops::ControlFlow;

use serde_json::Value;

use crate::methods::*;
use crate::{
    server::Service,
    server_browser::BrowserCall,
    server_codec::{decode_params, encode_result},
    server_control::ControlService as _,
    server_global_files::GlobalFilesCall,
    server_host::{Caller, HostCall, HostService as _},
    server_mcp_status::McpStatusService as _,
    server_mesh::MeshCall,
    server_sync::SyncCall,
    ErrorCode, RpcError,
};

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
    CancelSession(SessionCancelParams),
    SteerSession(SessionSteerQuery),
    UnsteerSession(SessionUnsteerParams),
    AnswerSession(SessionAnswerQuery),
    AnswerQuestion(SessionAnswerQuestionParams),
    AnswerQuestionByAgent(SessionAnswerQuestionByAgentParams),
    ControlAct(SessionControlActParams),
    HoldSession(SessionHoldParams),
    SurfaceAction(SessionSurfaceActionParams),
    ConfigureSession(SessionConfigureParams),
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
    RenameSession(SessionRenameParams),
    MarkSession(SessionMarkParams),
    SeeSession(SessionSeenParams),
    DeleteSession(SessionDeleteParams),
    PruneWorktrees(WorktreePruneParams),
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
    Sync(SyncCall),
    Browser(BrowserCall),
    Mesh(MeshCall),
    Host(HostCall),
}

/// How a connection runs a call it read ([`ServiceCall::schedule`]).
pub(crate) enum Schedule {
    /// In the connection's ordered lane, once the lane's earlier calls
    /// answered.
    Lane,
    /// In a task of its own, lined up on the session it takes in turn as
    /// it is read.
    InTurn(SessionId),
    /// At once, in a task of its own.
    OwnTask,
    /// By the connection's reader itself, before it reads the next request:
    /// a call that must keep its place among the calls read after it, and
    /// never waits ([`crate::ShellService`]).
    InPlace,
}

impl ServiceCall {
    /// Decodes a post-handshake request for the service, or refuses a method
    /// the protocol does not define.
    pub(crate) fn decode(method: &str, params: Option<Value>) -> Result<Self, RpcError> {
        match method {
            method if GlobalFilesCall::handles(method) => {
                GlobalFilesCall::decode(method, params).map(Self::GlobalFiles)
            }
            method if method.starts_with(SyncCall::PREFIX) => {
                SyncCall::decode(method, params).map(Self::Sync)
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
            SESSION_CANCEL => decode_params::<SessionCancel>(params).map(Self::CancelSession),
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
            SESSION_RENAME => decode_params::<SessionRename>(params).map(Self::RenameSession),
            SESSION_MARK => decode_params::<SessionMarkMethod>(params).map(Self::MarkSession),
            SESSION_SEEN => decode_params::<SessionSeenMethod>(params).map(Self::SeeSession),
            SESSION_DELETE => decode_params::<SessionDelete>(params).map(Self::DeleteSession),
            WORKTREE_PRUNE => decode_params::<WorktreePrune>(params).map(Self::PruneWorktrees),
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
            | Self::CancelSession(SessionCancelParams { session, .. })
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
            | Self::RenameSession(SessionRenameParams { session, .. })
            | Self::MarkSession(SessionMarkParams { session, .. }) => Some(session),
            Self::Browser(call) => call.session(),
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
            | Self::DeleteSession(_)
            | Self::ListSessionBackground
            | Self::ListSessionPullRequests(_)
            | Self::PruneWorktrees(_)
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
            | Self::Sync(_) => None,
        }
    }

    /// How the connection runs the call: in the ordered lane, lined up on
    /// the session it takes in turn, or at once in a task of its own.
    pub(crate) fn schedule(&self) -> Schedule {
        match self {
            // Driving a browser for a person: each input after the last.
            Self::Browser(call) if call.drives() => Schedule::Lane,
            Self::Browser(_) => Schedule::OwnTask,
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
            | Self::RenameSession(_)
            | Self::MarkSession(_)
            | Self::SeeSession(_)
            | Self::DeleteSession(_)
            | Self::PruneWorktrees(_)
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
            | Self::Sync(_)
            | Self::Mesh(_) => Schedule::OwnTask,
            Self::Host(call) if call.in_place() => Schedule::InPlace,
            Self::Host(_) => Schedule::OwnTask,
        }
    }

    /// Runs the call, which `caller` made, returning its answer.
    pub(crate) async fn run<Svc: Service>(
        self,
        service: &Svc,
        caller: Caller,
    ) -> Result<Value, RpcError> {
        // A linked machine's call runs as `LinkedService` decides, or is
        // refused, unless it only reads.
        let call = match caller.bridge_peer() {
            Some(peer) => match self.run_linked(service.host().linked(), peer).await {
                ControlFlow::Break(answered) => return answered,
                ControlFlow::Continue(read) => read,
            },
            None => self,
        };
        match call {
            Self::Status => {
                let mut answer = service.answer_status().await;
                answer.identity = answer.identity.or_else(|| service.identity());
                encode_result::<StatusAnswered>(&answer)
            }
            Self::Stop => {
                service.stop().await;
                encode_result::<Stop>(&StopResponse {})
            }
            Self::Restart => {
                service.host().restart_asked(&caller);
                service.restart().await;
                encode_result::<Restart>(&RestartResponse {})
            }
            Self::Replace(params) => encode_result::<Replace>(&service.replace(params).await?),
            Self::NewSession(query) => {
                encode_result::<SessionNew>(&service.new_session_query(*query).await?)
            }
            Self::ForkSession(params) => {
                encode_result::<SessionFork>(&service.fork_session(params).await?)
            }
            Self::PromptSession(mut query) => {
                query.frontend = caller.frontend;
                query.role = caller.role;
                encode_result::<SessionPromptAnswered>(&service.answer_prompt_query(query).await?)
            }
            Self::PromptSent(params) => {
                encode_result::<SessionPromptSent>(&service.prompt_sent(params).await?)
            }
            Self::CancelSession(params) => {
                encode_result::<SessionCancel>(&service.cancel_session(params).await?)
            }
            Self::SteerSession(mut query) => {
                query.role = caller.role;
                encode_result::<SessionSteer>(&service.steer_session_query(query).await?)
            }
            Self::UnsteerSession(params) => {
                encode_result::<SessionUnsteer>(&service.unsteer_session(params).await?)
            }
            Self::AnswerSession(query) => {
                encode_result::<SessionAnswer>(&service.answer_session_query(query).await?)
            }
            Self::AnswerQuestion(params) => {
                encode_result::<SessionAnswerQuestion>(&service.answer_question(params).await?)
            }
            Self::AnswerQuestionByAgent(params) => encode_result::<SessionAnswerQuestionByAgent>(
                &service.answer_question_by_agent(params).await?,
            ),
            Self::ControlAct(params) => {
                encode_result::<SessionControlAct>(&service.host().control().act(params).await?)
            }
            Self::SurfaceAction(params) => {
                encode_result::<SessionSurfaceAction>(&service.surface_action(params).await?)
            }
            Self::HoldSession(params) => {
                encode_result::<SessionHold>(&service.hold_session(params).await?)
            }
            Self::ConfigureSession(params) => {
                encode_result::<SessionConfigure>(&service.configure_session(params).await?)
            }
            Self::SessionMcp(params) => {
                encode_result::<SessionMcpAnswered>(&service.answer_session_mcp(params).await?)
            }
            Self::SessionMcpCatalog(params) => {
                encode_result::<SessionMcpCatalogRead>(&service.session_mcp_catalog(params).await?)
            }
            Self::SessionMcpResource(params) => encode_result::<SessionMcpResourceRead>(
                &service.session_mcp_resource(params).await?,
            ),
            Self::SessionMcpComplete(params) => {
                encode_result::<SessionMcpComplete>(&service.session_mcp_complete(params).await?)
            }
            Self::SessionMcpReload(params) => encode_result::<SessionMcpReloadAnswered>(
                &service.answer_session_mcp_reload(params).await?,
            ),
            Self::SessionProcesses(params) => {
                encode_result::<SessionProcesses>(&service.session_processes(params).await?)
            }
            Self::ListSessionBackground => encode_result::<SessionBackgroundListAnswered>(
                &service.answer_session_background_list().await?,
            ),
            Self::SessionBackgroundStop(params) => encode_result::<SessionBackgroundStop>(
                &service.session_background_stop(params).await?,
            ),
            Self::SessionBackgroundHold(params) => encode_result::<SessionBackgroundHold>(
                &service.session_background_hold(params).await?,
            ),
            Self::SessionBackgroundEnded(params) => encode_result::<SessionBackgroundEnded>(
                &service.session_background_ended(params).await?,
            ),
            Self::ListSessionPullRequests(params) => encode_result::<SessionPullRequestList>(
                &service.list_session_pull_requests(params).await?,
            ),
            Self::ShowSessionPullRequest(params) => encode_result::<SessionPullRequestShow>(
                &service.show_session_pull_request(params).await?,
            ),
            Self::LinkSessionPullRequest(params) => encode_result::<SessionPullRequestLink>(
                &service.link_session_pull_request(params).await?,
            ),
            Self::UnlinkSessionPullRequest(params) => encode_result::<SessionPullRequestUnlink>(
                &service.unlink_session_pull_request(params).await?,
            ),
            Self::InspectSession(params) => {
                encode_result::<SessionInspect>(&service.inspect_session(params).await?)
            }
            Self::ReportSession(params) => {
                encode_result::<SessionReportRead>(&service.report_session(params).await?)
            }
            Self::SessionTree(params) => {
                encode_result::<SessionTree>(&service.session_tree(params).await?)
            }
            Self::SessionHistory(params) => {
                encode_result::<SessionHistory>(&service.session_history(params).await?)
            }
            Self::SessionToolOutput(params) => {
                encode_result::<SessionToolOutput>(&service.session_tool_output(params).await?)
            }
            Self::PreviewSessionRewind(params) => encode_result::<SessionRewindPreview>(
                &service.preview_session_rewind(params).await?,
            ),
            Self::RewindSession(params) => {
                encode_result::<SessionRewind>(&service.rewind_session(params).await?)
            }
            Self::ReloadSessionHooks(params) => {
                encode_result::<SessionHooksReload>(&service.reload_session_hooks(params).await?)
            }
            Self::RefreshSessionCommands(params) => encode_result::<SessionCommandsRefresh>(
                &service.refresh_session_commands(params).await?,
            ),
            Self::ListSessions(params) => {
                encode_result::<SessionList>(&service.list_sessions(params).await?)
            }
            Self::ListSessionsDetailed(params) => {
                encode_result::<SessionListDetailed>(&service.list_sessions_detailed(params).await?)
            }
            Self::ListOwnedSessions(params) => {
                encode_result::<SessionOwned>(&service.list_owned_sessions(params).await?)
            }
            Self::SearchSessions(params) => {
                encode_result::<SessionSearch>(&service.search_sessions(params).await?)
            }
            Self::RenameSession(params) => {
                encode_result::<SessionRename>(&service.rename_session(params).await?)
            }
            Self::MarkSession(params) => {
                encode_result::<SessionMarkMethod>(&service.mark_session(params).await?)
            }
            Self::SeeSession(params) => {
                encode_result::<SessionSeenMethod>(&service.see_session(params).await?)
            }
            Self::DeleteSession(params) => {
                encode_result::<SessionDelete>(&service.delete_session(params).await?)
            }
            Self::PruneWorktrees(params) => {
                encode_result::<WorktreePrune>(&service.prune_worktrees(params).await?)
            }
            Self::ListRuntimes(params) => {
                encode_result::<RuntimeList>(&service.list_runtimes(params).await?)
            }
            Self::ReadUsageHistory(params) => {
                encode_result::<UsageHistoryRead>(&service.read_usage_history(params).await?)
            }
            Self::ReadLimits(params, _) if caller.bridge_device().is_some() => {
                if params.scope != LimitsScope::Stored {
                    return Err(RpcError::new(
                        ErrorCode::LocalOnly,
                        "only stored limits are available to devices",
                    ));
                }
                encode_result::<LimitsRead>(&service.read_device_limits(params.refresh).await?)
            }
            Self::ReadLimits(params, models) => {
                encode_result::<LimitsRead>(&service.read_limits(params, models).await?)
            }
            Self::ListProviders(params) => {
                encode_result::<ProviderList>(&service.list_providers(params).await?)
            }
            Self::MonitorGet(params) => {
                encode_result::<MonitorGet>(&service.get_monitor(caller.connection, params).await?)
            }
            Self::MonitorValidate(params) => encode_result::<MonitorValidate>(
                &service.validate_monitor(caller.connection, params).await?,
            ),
            Self::MonitorEnable(params) => encode_result::<MonitorEnable>(
                &service.enable_monitor(caller.connection, params).await?,
            ),
            Self::GetCliProxyApi(params) => {
                encode_result::<CliProxyApiGet>(&service.get_cliproxyapi(params).await?)
            }
            Self::SetCliProxyApi(params) => {
                encode_result::<CliProxyApiSet>(&service.set_cliproxyapi(params).await?)
            }
            Self::SaveAuthKey(params) => {
                encode_result::<AuthKey>(&service.save_auth_key(params).await?)
            }
            Self::LogoutAuth(params) => {
                encode_result::<AuthLogout>(&service.logout_auth(params).await?)
            }
            Self::ListAuths(params) => {
                encode_result::<AuthList>(&service.list_auths(params).await?)
            }
            Self::ListMcpServers(params) => {
                encode_result::<McpList>(&service.list_mcp_servers(params).await?)
            }
            Self::GetMcpStatus(params) => {
                encode_result::<McpGet>(&service.host().mcp_status().get(params).await?)
            }
            Self::ListHooks(params) => {
                encode_result::<HooksList>(&service.list_hooks(params).await?)
            }
            Self::ReadHooksFile(params) => {
                encode_result::<HooksFileGet>(&service.read_hooks_file(params).await?)
            }
            Self::WriteHooksFile(params) => {
                encode_result::<HooksFileSet>(&service.write_hooks_file(params).await?)
            }
            Self::GetHooksConfig(params) => {
                encode_result::<HooksConfigGet>(&service.read_hooks_config(params).await?)
            }
            Self::SetHooksConfig(params) => {
                encode_result::<HooksConfigSet>(&service.write_hooks_config(params).await?)
            }
            Self::ListAgents(params) => {
                encode_result::<AgentsList>(&service.list_agents(params).await?)
            }
            Self::SetAgentModel(params) => {
                encode_result::<AgentsModelSet>(&service.set_agent_model(params).await?)
            }
            Self::ReadAgentFile(params) => {
                encode_result::<AgentsFileGet>(&service.read_agent_file(params).await?)
            }
            Self::WriteAgentFile(params) => {
                encode_result::<AgentsFileSet>(&service.write_agent_file(params).await?)
            }
            Self::DeleteAgentFile(params) => {
                encode_result::<AgentsFileDelete>(&service.delete_agent_file(params).await?)
            }
            Self::ListPlugins(params) => {
                encode_result::<PluginsList>(&service.list_plugins(params).await?)
            }
            Self::InstallPlugin(params) => {
                encode_result::<PluginsInstall>(&service.install_plugin(params).await?)
            }
            Self::UpdatePlugins(params) => {
                encode_result::<PluginsUpdate>(&service.update_plugins(params).await?)
            }
            Self::SetPluginEnabled(params) => {
                encode_result::<PluginsSetEnabled>(&service.set_plugin_enabled(params).await?)
            }
            Self::RemovePlugin(params) => {
                encode_result::<PluginsRemove>(&service.remove_plugin(params).await?)
            }
            Self::CancelLogin(params) => {
                encode_result::<AuthLoginCancel>(&service.cancel_login(params).await?)
            }
            Self::CompleteMcpLogin(params) => {
                encode_result::<McpLoginComplete>(&service.complete_mcp_login(params).await?)
            }
            Self::ChooseStore(params) => {
                encode_result::<AuthChooseStore>(&service.choose_store(params).await?)
            }
            Self::ConfigSchema => {
                encode_result::<ConfigSchemaAnswered>(&service.answer_config_schema().await?)
            }
            Self::RegisterConfig(params) => {
                encode_result::<ConfigRegister>(&service.register_config(params).await?)
            }
            Self::SetConfig(params) => {
                encode_result::<ConfigSet>(&service.set_config(params).await?)
            }
            Self::GetMcpConfig(params) => {
                encode_result::<McpConfigGet>(&service.mcp_config_get(params).await?)
            }
            Self::SetMcpConfig(params) => {
                encode_result::<McpConfigSet>(&service.mcp_config_set(params).await?)
            }
            Self::SetMcpSecret(params) => {
                encode_result::<McpSecretSet>(&service.mcp_secret_set(params).await?)
            }
            Self::DeleteMcpSecret(params) => {
                encode_result::<McpSecretDelete>(&service.mcp_secret_delete(params).await?)
            }
            Self::ProbeMcpServer(params) => {
                encode_result::<McpProbe>(&service.mcp_probe(params).await?)
            }
            Self::GetConfigTable(params) => {
                encode_result::<ConfigTableGet>(&service.get_config_table(params).await?)
            }
            Self::SetConfigTable(params) => {
                encode_result::<ConfigTableSet>(&service.set_config_table(params).await?)
            }
            Self::RefreshModels(params) => {
                encode_result::<ModelRefresh>(&service.refresh_models(params).await?)
            }
            Self::GlobalFiles(call) => call.run(service).await,
            Self::Sync(call) => call.run(service).await,
            Self::Mesh(call) => call.run(service.host().mesh(), caller).await,
            Self::Browser(call) => call.run(service, caller.connection).await,
            Self::Host(call) => call.run(service.host(), caller).await,
        }
    }
}

#[cfg(test)]
#[path = "server_calls_tests.rs"]
mod tests;
