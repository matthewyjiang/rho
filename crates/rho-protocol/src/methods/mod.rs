//! Method and notification names and their params and result types.
//!
//! Names are `rho/<area>/<verb>`, except the connection-level `rho/hello`.
//! Params and results ignore unknown fields so a protocol minor can add
//! optional fields without breaking older peers. Ids are strings.
//!
//! | Method | Params | Result |
//! |---|---|---|
//! | [`HELLO`] | [`HelloParams`] | [`HelloResponse`] |
//! | [`DAEMON_STATUS`] | [`StatusParams`] | [`DaemonStatus`] |
//! | [`DAEMON_STOP`] | [`StopParams`] | [`StopResponse`] |
//! | [`DAEMON_RESTART`] | [`RestartParams`] | [`RestartResponse`] |
//! | [`DAEMON_REPLACE`] | [`ReplaceParams`] | [`ReplaceResponse`] |
//! | [`SESSION_NEW`] | [`SessionNewQuery`]: [`SessionNewParams`], with the runtime beside it | [`SessionNewResponse`] |
//! | [`SESSION_FORK`] | [`SessionForkParams`] | [`SessionForkResponse`] |
//! | [`SESSION_PROMPT`] | [`SessionPromptParams`] | [`SessionPromptResponse`] |
//! | [`SESSION_PROMPT_SENT`] | [`SessionPromptSentParams`] | [`SessionPromptSentResponse`] |
//! | [`SESSION_CANCEL`] | [`SessionCancelParams`] | [`SessionCancelResponse`] |
//! | [`SESSION_STEER`] | [`SessionSteerParams`] | [`SessionSteerResponse`] |
//! | [`SESSION_UNSTEER`] | [`SessionUnsteerParams`] | [`SessionUnsteerResponse`] |
//! | [`SESSION_ANSWER`] | [`SessionAnswerParams`] | [`SessionAnswerResponse`] |
//! | [`SESSION_ANSWER_QUESTION`] | [`SessionAnswerQuestionParams`] | [`SessionAnswerQuestionResponse`] |
//! | [`SESSION_ANSWER_QUESTION_BY_AGENT`] | [`SessionAnswerQuestionByAgentParams`] | [`SessionAnswerQuestionByAgentResponse`] |
//! | [`SESSION_HOLD`] | [`SessionHoldParams`] | [`SessionHoldResponse`] |
//! | [`SESSION_SURFACE_ACTION`] | [`SessionSurfaceActionParams`] | [`SessionSurfaceActionResponse`] |
//! | [`SESSION_ATTACH`] | [`SessionAttachParams`] | [`SessionAttachResponse`] |
//! | [`SESSION_OBSERVE`] | [`SessionObserveParams`] | [`SessionAttachResponse`] |
//! | [`SESSION_DETACH`] | [`SessionDetachParams`] | [`SessionDetachResponse`] |
//! | [`SESSION_MCP`] | [`SessionMcpParams`] | [`SessionMcpInventory`] |
//! | [`SESSION_MCP_CATALOG`] | [`SessionMcpCatalogParams`] | [`SessionMcpCatalog`] |
//! | [`SESSION_MCP_RESOURCE`] | [`SessionMcpResourceParams`] | [`SessionMcpResourceResponse`] |
//! | [`SESSION_MCP_COMPLETE`] | [`SessionMcpCompleteParams`] | [`SessionMcpCompleteResponse`] |
//! | [`SESSION_PROCESSES`] | [`SessionProcessesParams`] | [`SessionProcessesResponse`] |
//! | [`SESSION_BACKGROUND_LIST`] | [`SessionBackgroundListParams`] | [`SessionBackgroundListResponse`] |
//! | [`SESSION_BACKGROUND_STOP`] | [`SessionBackgroundStopParams`] | [`SessionBackgroundStopResponse`] |
//! | [`SESSION_BACKGROUND_HOLD`] | [`SessionBackgroundHoldParams`] | [`SessionBackgroundHoldResponse`] |
//! | [`SESSION_PULL_REQUEST_LIST`] | [`SessionPullRequestListParams`] | [`SessionPullRequestListResponse`] |
//! | [`SESSION_PULL_REQUEST_SHOW`] | [`SessionPullRequestShowParams`] | [`SessionPullRequestShowResponse`] |
//! | [`SESSION_PULL_REQUEST_LINK`] | [`SessionPullRequestLinkParams`] | [`SessionPullRequestLinkResponse`] |
//! | [`SESSION_PULL_REQUEST_UNLINK`] | [`SessionPullRequestUnlinkParams`] | [`SessionPullRequestUnlinkResponse`] |
//! | [`SESSION_INSPECT`] | [`SessionInspectParams`] | [`SessionInspectResponse`] |
//! | [`SESSION_REPORT`] | [`SessionReportParams`] | [`SessionReportResponse`] |
//! | [`SESSION_TREE`] | [`SessionTreeParams`] | [`SessionTreeResponse`] |
//! | [`SESSION_REWIND_PREVIEW`] | [`SessionRewindPreviewParams`] | [`SessionRewindPreviewResponse`] |
//! | [`SESSION_REWIND`] | [`SessionRewindParams`] | [`SessionRewindResponse`] |
//! | [`SESSION_HOOKS_RELOAD`] | [`SessionHooksReloadParams`] | [`SessionHooksReloadResponse`] |
//! | [`SESSION_CONFIGURE`] | [`SessionConfigureParams`] | [`SessionConfigureResponse`] |
//! | [`SESSION_LIST`] | [`SessionListParams`] | [`SessionListResponse`] |
//! | [`SESSION_LIST_DETAILED`] | [`SessionListParams`] | [`SessionListDetailedResponse`] |
//! | [`SESSION_OWNED`] | [`SessionOwnedParams`] | [`SessionOwnedResponse`] |
//! | [`SESSION_SEARCH`] | [`SessionSearchParams`] | [`SessionSearchResponse`] |
//! | [`SESSION_RENAME`] | [`SessionRenameParams`] | [`SessionRenameResponse`] |
//! | [`SESSION_MARK`] | [`SessionMarkParams`] | [`SessionMarkResponse`] |
//! | [`SESSION_DELETE`] | [`SessionDeleteParams`] | [`SessionDeleteResponse`] |
//! | [`JOB_LIST`] | [`JobListQuery`]: [`JobListParams`], with whether to follow beside it | [`JobListResponse`] |
//! | [`WORKTREE_PRUNE`] | [`WorktreePruneParams`] | [`WorktreePruneResponse`] |
//! | [`RUNTIME_LIST`] | [`RuntimeListParams`] | [`RuntimeListResponse`] |
//! | [`AUTH_LIST`] | [`AuthListParams`] | [`AuthListResponse`] |
//! | [`AUTH_KEY`] | [`AuthKeyParams`] | [`AuthKeyResponse`] |
//! | [`AUTH_LOGOUT`] | [`AuthLogoutParams`] | [`AuthLogoutResponse`] |
//! | [`AUTH_LOGIN`] | [`AuthLoginParams`] | [`AuthLoginResponse`] |
//! | [`AUTH_LOGIN_CANCEL`] | [`AuthLoginCancelParams`] | [`AuthLoginCancelResponse`] |
//! | [`AUTH_CHOOSE_STORE`] | [`AuthChooseStoreParams`] | [`AuthChooseStoreResponse`] |
//! | [`CONFIG_SCHEMA`] | [`ConfigSchemaParams`] | [`ConfigSchema`] |
//! | [`CONFIG_REGISTER`] | [`ConfigRegisterParams`] | [`ConfigRegisterResponse`] |
//! | [`CONFIG_GET`] | [`ConfigGetParams`] | [`ConfigGetResponse`] |
//! | [`CONFIG_SET`] | [`ConfigSetParams`] | [`ConfigSetResponse`] |
//! | [`CONFIG_TABLE_GET`] | [`ConfigTableGetParams`] | [`ConfigTableGetResponse`] |
//! | [`CONFIG_TABLE_SET`] | [`ConfigTableSetParams`] | [`ConfigTableSetResponse`] |
//! | [`MODEL_LIST`] | [`ModelListParams`] | [`ModelList`] |
//! | [`MODEL_REFRESH`] | [`ModelRefreshParams`] | [`ModelRefreshResponse`] |
//! | [`MCP_LIST`] | [`McpListParams`] | [`McpListResponse`] |
//! | [`HOOKS_LIST`] | [`HooksListParams`] | [`HooksListResponse`] |
//! | [`HOOKS_FILE_GET`] | [`HooksFileGetParams`] | [`HooksFileGetResponse`] |
//! | [`HOOKS_FILE_SET`] | [`HooksFileSetParams`] | [`HooksFileSetResponse`] |
//! | [`HOOKS_CONFIG_GET`] | [`HooksConfigGetParams`] | [`HooksConfigGetResponse`] |
//! | [`HOOKS_CONFIG_SET`] | [`HooksConfigSetParams`] | [`HooksConfigSetResponse`] |
//! | [`PLUGINS_LIST`] | [`PluginsListParams`] | [`PluginsListResponse`] |
//! | [`PLUGINS_INSTALL`] | [`PluginsInstallParams`] | [`PluginsInstallResponse`] |
//! | [`PLUGINS_UPDATE`] | [`PluginsUpdateParams`] | [`PluginsUpdateResponse`] |
//! | [`PLUGINS_SET_ENABLED`] | [`PluginsSetEnabledParams`] | [`PluginsSetEnabledResponse`] |
//! | [`PLUGINS_REMOVE`] | [`PluginsRemoveParams`] | [`PluginsRemoveResponse`] |
//! | [`SYNC_RECIPIENT`] | [`SyncRecipientParams`] | [`SyncRecipientResponse`] |
//! | [`SYNC_EXPORT`] | [`SyncExportParams`] | [`SyncExportResponse`] |
//! | [`SYNC_COMPARE`] | [`SyncCompareParams`] | [`SyncCompareResponse`] |
//! | [`SYNC_IMPORT_KEYS`] | [`SyncImportKeysParams`] | [`SyncImportKeysResponse`] |
//! | [`SYNC_STATUS`] | [`SyncStatusParams`] | [`SyncStatusResponse`] |
//! | [`SYNC_REVERT`] | [`SyncRevertParams`] | [`SyncRevertResponse`] |
//! | [`SYNC_DISCARD`] | [`SyncDiscardParams`] | [`SyncDiscardResponse`] |
//! | [`BROWSER_WATCH`] | [`BrowserWatchParams`] | [`BrowserWatchResponse`] |
//! | [`BROWSER_FRAME_ACK`] | [`BrowserFrameAckParams`] | [`BrowserFrameAckResponse`] |
//! | [`BROWSER_UNWATCH`] | [`BrowserUnwatchParams`] | [`BrowserUnwatchResponse`] |
//! | [`BROWSER_INPUT`] | [`BrowserInputParams`] | [`BrowserInputResponse`] |
//! | [`BROWSER_NAVIGATE`] | [`BrowserNavigateParams`] | [`BrowserNavigateResponse`] |
//! | [`BROWSER_TAB`] | [`BrowserTabParams`] | [`BrowserTabResponse`] |
//! | [`BROWSER_CONTROL`] | [`BrowserControlParams`] | [`BrowserControlResponse`] |
//! | [`BROWSER_CLOSE`] | [`BrowserCloseParams`] | [`BrowserCloseResponse`] |
//!
//! The daemon sends these notifications; clients send none.
//!
//! | Notification | Params |
//! |---|---|
//! | [`SESSION_EVENT`] | [`SessionEventEnvelope`]: [`SessionEventParams`], with the event's time and notification beside it |
//! | [`SESSION_DETACHED`] | [`SessionDetachedParams`] |
//! | [`AUTH_LOGIN_PROMPT`] | [`AuthLoginPromptParams`] |
//! | [`AUTH_LOGIN_FINISHED`] | [`AuthLoginFinishedParams`] |
//! | [`CONFIG_CHANGED`] | [`ConfigChangedParams`] |
//! | [`MODEL_CHANGED`] | [`ModelList`] |
//! | [`JOB_CHANGED`] | [`JobChangedParams`] |
//! | [`DAEMON_STOPPING`] | [`DaemonStoppingParams`] |
//! | [`BROWSER_FRAME`] | [`BrowserFrameParams`] |
//!
//! [`crate::schema`] publishes every method and notification as JSON Schema.
//! Enums that read values they do not know as `Unknown`, so a protocol minor
//! may add values, have their `Unknown` variant marked `x-rho-other` there,
//! where it matches every value the enum does not list. Absent optional
//! fields are omitted, never sent as `null`, so one schema describes both
//! directions.

use schemars::JsonSchema;
use serde::{de::DeserializeOwned, Serialize};

mod auth;
mod background;
mod browser;
mod catalog;
mod config;
mod config_table;
mod daemon;
mod event;
mod grant;
mod hooks_config;
mod hooks_file;
mod hooks_list;
mod input;
mod inspect;
mod job;
mod login;
mod mark;
mod mcp;
mod mcp_answer;
mod mcp_config;
mod mcp_list;
mod mcp_probe;
mod mcp_secret;
mod models;
mod options;
mod outcome;
mod plugins;
mod process;
mod pull_request;
mod pull_request_detail;
mod runtime;
mod session;
mod session_hooks;
mod setup;
mod store;
mod surface;
mod sync;
mod sync_journal;
mod tree;
mod worktree;

pub use auth::{
    AuthKeyParams, AuthKeyResponse, AuthKind, AuthListParams, AuthListResponse, AuthLogoutParams,
    AuthLogoutResponse, AuthStatus, AuthSummary, EnvironmentOverride, UncheckedKey,
    UncheckedReason, AUTH_KEY, AUTH_LIST, AUTH_LOGOUT,
};
pub use background::{
    BackgroundItem, BackgroundStatus, BackgroundWork, ListedBackgroundWork,
    ListedSessionBackground, SessionBackground, SessionBackgroundHoldParams,
    SessionBackgroundHoldResponse, SessionBackgroundListAnswer, SessionBackgroundListParams,
    SessionBackgroundListResponse, SessionBackgroundStopParams, SessionBackgroundStopResponse,
    SubagentRef, SESSION_BACKGROUND_HOLD, SESSION_BACKGROUND_LIST, SESSION_BACKGROUND_STOP,
};
pub use browser::{
    BrowserCloseParams, BrowserCloseResponse, BrowserControlDriver, BrowserControlParams,
    BrowserControlResponse, BrowserDestination, BrowserDriver, BrowserFrameAckParams,
    BrowserFrameAckResponse, BrowserFrameParams, BrowserInput, BrowserInputParams,
    BrowserInputResponse, BrowserKeyAction, BrowserModifiers, BrowserMouseAction,
    BrowserMouseButton, BrowserNavigateParams, BrowserNavigateResponse, BrowserState, BrowserTab,
    BrowserTabAction, BrowserTabParams, BrowserTabResponse, BrowserUnwatchParams,
    BrowserUnwatchResponse, BrowserViewport, BrowserWatchId, BrowserWatchParams,
    BrowserWatchResponse, SessionBrowser, BROWSER_CLOSE, BROWSER_CONTROL, BROWSER_FRAME,
    BROWSER_FRAME_ACK, BROWSER_INPUT, BROWSER_NAVIGATE, BROWSER_TAB, BROWSER_UNWATCH,
    BROWSER_WATCH,
};
pub use catalog::{
    DeleteWork, DetailedSessionSummary, ExcerptRole, OwnedAs, OwnedSession, SearchExcerpt,
    SearchLocation, SessionDeleteParams, SessionDeleteResponse, SessionListDetailedResponse,
    SessionListParams, SessionListResponse, SessionOwnedParams, SessionOwnedResponse,
    SessionRenameParams, SessionRenameResponse, SessionSearchHit, SessionSearchParams,
    SessionSearchResponse, SessionSummary, SESSION_DELETE, SESSION_LIST, SESSION_LIST_DETAILED,
    SESSION_OWNED, SESSION_RENAME, SESSION_SEARCH,
};
pub use config::{
    Applies, ClientName, ConfigCategory, ConfigChangedParams, ConfigError, ConfigGetParams,
    ConfigGetResponse, ConfigLayer, ConfigNamespace, ConfigRegisterParams, ConfigRegisterResponse,
    ConfigRevision, ConfigSchema, ConfigSchemaParams, ConfigSetParams, ConfigSetResponse,
    ConfigWriter, FileOnlyTable, IntegerUnit, InvalidClientName, ModelRuntime, ModelSelection,
    SettingChange, SettingChoice, SettingEntry, SettingKey, SettingKind, SettingSpec, SettingValue,
    ValueSource, CONFIG_CHANGED, CONFIG_GET, CONFIG_REGISTER, CONFIG_SCHEMA, CONFIG_SET,
};
pub use config_table::{
    ConfigTable, ConfigTableGetParams, ConfigTableGetResponse, ConfigTableSetParams,
    ConfigTableSetResponse, TableChange, TableEntry, CONFIG_TABLE_GET, CONFIG_TABLE_SET,
};
pub use daemon::{
    ClientCapability, ClientHello, ClientInfo, ClientRole, DaemonEnding, DaemonFeature, DaemonInfo,
    DaemonStatus, DaemonStatusAnswer, DaemonStoppingParams, HelloAnswer, HelloParams,
    HelloResponse, PendingUpgrade, ReplaceParams, ReplaceResponse, RestartParams, RestartResponse,
    StatusParams, StopParams, StopResponse, DAEMON_REPLACE, DAEMON_RESTART, DAEMON_STATUS,
    DAEMON_STOP, DAEMON_STOPPING, HELLO,
};
pub use event::{
    CacheWarmProgress, CardTone, CompactionCounts, CompactionId, CompactionStatus,
    CompactionTrigger, ContentBlock, Cursor, IdempotencyKey, Location, MessageId, PlanEntry,
    PlanStatus, RetryReason, Seq, SessionActivity, SessionEvent, SessionRef, SteerId, StreamId,
    ToolCallId, ToolCallUpdate, ToolContent, ToolKind, ToolStatus, TurnId,
};
pub use grant::{GrantAccess, GrantWorkspaces, SessionGrant};
pub use hooks_config::{
    HookConfigChange, HookConfigEntry, HooksConfigGetParams, HooksConfigGetResponse,
    HooksConfigScope, HooksConfigSetParams, HooksConfigSetResponse, HOOKS_CONFIG_GET,
    HOOKS_CONFIG_SET,
};
pub use hooks_file::{
    HooksFileGetParams, HooksFileGetResponse, HooksFileSetParams, HooksFileSetResponse,
    HOOKS_FILE_GET, HOOKS_FILE_SET,
};
pub use hooks_list::{
    HooksFile, HooksFileScope, HooksFileStatus, HooksListParams, HooksListResponse,
    HooksProjectTrust, HOOKS_LIST,
};
pub use input::{
    ApprovalAsk, ApprovalSource, Ask, Choice, DefaultAnswer, DefaultStyle, InputAnswer, InputAsker,
    InputRequest, InputRequestId, InputTimeout, Operation, PathScope, PermissionMode,
    PlanApprovalAsk, Question, QuestionAnswer, QuestionAsk, Resolution, SecretAsk,
    SecretDestination, SecretValue, Selection, SessionAnswerParams,
    SessionAnswerQuestionByAgentParams, SessionAnswerQuestionByAgentResponse,
    SessionAnswerQuestionParams, SessionAnswerQuestionResponse, SessionAnswerResponse,
    SessionControlAction, SessionHoldParams, SessionHoldResponse, SESSION_ANSWER,
    SESSION_ANSWER_QUESTION, SESSION_ANSWER_QUESTION_BY_AGENT, SESSION_HOLD,
};
pub use inspect::{
    CompactionCheck, CompactionContextSize, CompactionExtent, CompactionReread, CompactionRun,
    CompactionRunOutcome, CompactionRunTrigger, CompactionSize, CompactionSkipReason,
    CompactionThreshold, CompactionTier, CompletedCompactions, ContextBasis, ContextMessageKind,
    ContextMessagePart, ContextPromptPart, ContextToolResultPart, ContextToolSchemaPart,
    HookActivityRecord, HookContract, HookEvent, HookOutcome, HookStatus, HookTools, HookWarning,
    InvalidHooksFile, PromptSourceKind, ProviderContextBlockId, SessionCompactionReport,
    SessionContextReport, SessionHooksReport, SessionInspectParams, SessionInspectResponse,
    SessionProviderContextReport, SessionReport, SessionReportData, SessionReportParams,
    SessionReportResponse, SkippedHooksFile, SummaryRequestPath, ToolSchemaOrigin, SESSION_INSPECT,
    SESSION_REPORT,
};
pub use job::{
    Budget, ChildInfo, ChildRole, FinishedJobs, JobChangedParams, JobId, JobKind, JobListParams,
    JobListQuery, JobListResponse, JobLive, JobState, JobSummary, JobUsage, QueuePlace,
    JOB_CHANGED, JOB_LIST,
};
pub use login::{
    AuthLoginCancelParams, AuthLoginCancelResponse, AuthLoginFinishedParams, AuthLoginParams,
    AuthLoginPromptParams, AuthLoginResponse, LoginFlow, LoginId, LoginOutcome, LoginPrompt,
    AUTH_LOGIN, AUTH_LOGIN_CANCEL, AUTH_LOGIN_FINISHED, AUTH_LOGIN_PROMPT,
};
pub use mark::{NewSessionMark, SessionMark, SessionMarkParams, SessionMarkResponse, SESSION_MARK};
pub use mcp::{
    SessionMcpCatalog, SessionMcpCatalogParams, SessionMcpCompleteParams,
    SessionMcpCompleteResponse, SessionMcpInventory, SessionMcpMode, SessionMcpParams,
    SessionMcpPrompt, SessionMcpPromptArgument, SessionMcpResource, SessionMcpResourceContent,
    SessionMcpResourceParams, SessionMcpResourceResponse, SessionMcpServer, SessionMcpStatus,
    SESSION_MCP, SESSION_MCP_CATALOG, SESSION_MCP_COMPLETE, SESSION_MCP_RESOURCE,
};
pub use mcp::{
    SessionMcpReloadOutcome, SessionMcpReloadParams, SessionMcpReloadResponse, SESSION_MCP_RELOAD,
};
pub use mcp_answer::{SessionMcpInventoryAnswer, SessionMcpReloadAnswer, SessionMcpServerAnswer};
pub use mcp_config::{
    McpConfigGetParams, McpConfigGetResponse, McpConfigSetParams, McpConfigSetResponse, McpSecret,
    McpSecretKind, McpSecretSlot, McpServerChange, McpServerEntry, SecretSource, MCP_CONFIG_GET,
    MCP_CONFIG_SET,
};
pub use mcp_list::{
    ConfiguredMcpServer, McpListParams, McpListResponse, McpSeenOutcome, McpServerSeen,
    McpServerSource, McpTransport, MCP_LIST,
};
pub use mcp_probe::{
    McpProbeDraft, McpProbeOutcome, McpProbeParams, McpProbeResponse, McpProbeSecret,
    McpProbeServer, MCP_PROBE,
};
pub use mcp_secret::{
    McpSecretDeleteParams, McpSecretDeleteResponse, McpSecretSetParams, McpSecretSetResponse,
    MCP_SECRET_DELETE, MCP_SECRET_SET,
};
pub use models::{
    ClaudeCliModel, ModelList, ModelListKind, ModelListParams, ModelListRefresh,
    ModelRefreshOutcome, ModelRefreshParams, ModelRefreshResponse, ModelRefreshTarget,
    MODEL_CHANGED, MODEL_LIST, MODEL_REFRESH,
};
pub use options::{
    CommandAudience, CommandKind, FastModeOptions, ModelChoice, ModelOptions, ModelRef,
    PermissionModeOptions, ReasoningLevel, ReasoningOptions, SessionChange, SessionCommand,
    SessionConfigureParams, SessionConfigureResponse, SessionOptions, StartedSessionDefaults,
    SESSION_CONFIGURE,
};
pub use outcome::{AnswerStop, TurnError, TurnErrorKind, TurnOutcome};
pub use plugins::{
    Plugin, PluginConflict, PluginInstallSource, PluginScope, PluginSource, PluginStatus,
    PluginTarget, PluginUpdate, PluginUpdateOutcome, PluginsInstallParams, PluginsInstallResponse,
    PluginsListParams, PluginsListResponse, PluginsRemoveParams, PluginsRemoveResponse,
    PluginsSetEnabledParams, PluginsSetEnabledResponse, PluginsUpdateParams, PluginsUpdateResponse,
    PLUGINS_INSTALL, PLUGINS_LIST, PLUGINS_REMOVE, PLUGINS_SET_ENABLED, PLUGINS_UPDATE,
};
pub use process::{
    ProcessChunk, ProcessOutput, ProcessOutputParams, ProcessState, ProcessStream, SessionProcess,
    SessionProcessesParams, SessionProcessesResponse, SESSION_PROCESSES,
};
pub use pull_request::{
    BranchLookup, BranchPullRequest, LinkedPullRequest, ListedSessionPullRequests, PullRequestId,
    PullRequestLinkOrigin, PullRequestRead, PullRequestRollup, PullRequestState,
    PullRequestSummary, PullRequestTarget, PullRequestTrouble, SessionPullRequestLinkParams,
    SessionPullRequestLinkResponse, SessionPullRequestListParams, SessionPullRequestListResponse,
    SessionPullRequestShowParams, SessionPullRequestShowResponse, SessionPullRequestUnlinkParams,
    SessionPullRequestUnlinkResponse, SessionPullRequests, SESSION_PULL_REQUEST_LINK,
    SESSION_PULL_REQUEST_LIST, SESSION_PULL_REQUEST_SHOW, SESSION_PULL_REQUEST_UNLINK,
};
pub use pull_request_detail::{
    PullRequestCheck, PullRequestCheckStatus, PullRequestDetail, PullRequestMergeMethod,
    PullRequestMergeable, PullRequestPost, PullRequestReview, PullRequestThread,
    PullRequestThreadState, PullRequestVerdict,
};
pub use runtime::{
    AgentNotForSessions, AgentRuntime, EngineUnsupported, RuntimeInfo, RuntimeListParams,
    RuntimeListResponse, RuntimeModels, SessionCapability, SessionCapabilityStatus, RUNTIME_LIST,
};
pub use session::{
    ClientEnvironment, DetachReason, ProjectTrustMismatch, PromptAuthor, Replay,
    SessionAttachParams, SessionAttachResponse, SessionCancelParams, SessionCancelResponse,
    SessionDetachParams, SessionDetachResponse, SessionDetachedParams, SessionEventEnvelope,
    SessionEventParams, SessionForkParams, SessionForkResponse, SessionId, SessionNewParams,
    SessionNewQuery, SessionNewResponse, SessionObserveParams, SessionPromptAnswer,
    SessionPromptParams, SessionPromptResponse, SessionPromptSentParams, SessionPromptSentResponse,
    SessionSteerParams, SessionSteerResponse, SessionUnsteerParams, SessionUnsteerResponse,
    SessionWorktree, UnsteerOutcome, SESSION_ATTACH, SESSION_CANCEL, SESSION_DETACH,
    SESSION_DETACHED, SESSION_EVENT, SESSION_FORK, SESSION_NEW, SESSION_OBSERVE, SESSION_PROMPT,
    SESSION_PROMPT_SENT, SESSION_STEER, SESSION_UNSTEER,
};
pub use session_hooks::{
    HooksReloadOutcome, SessionHooksReloadParams, SessionHooksReloadResponse, SESSION_HOOKS_RELOAD,
};
pub use setup::{
    ChildThreads, IdleWake, McpServer, SecretAsks, SecretMap, SessionPart, SessionSetup, SignIn,
    Surfaces, SystemPrompt, SystemPromptMode,
};
pub use store::{
    AuthChooseStoreParams, AuthChooseStoreResponse, CredentialStoreKind, CredentialStoreStatus,
    StoreSelectedBy, AUTH_CHOOSE_STORE,
};
pub use surface::{
    SessionSurfaceActionParams, SessionSurfaceActionResponse, SESSION_SURFACE_ACTION,
};
pub use sync::{
    CompareState, SealRecipient, SealSuite, SealedSecrets, SecretComparison, SecretItem,
    SyncCompareParams, SyncCompareResponse, SyncExportParams, SyncExportResponse,
    SyncRecipientParams, SyncRecipientResponse, SYNC_COMPARE, SYNC_EXPORT, SYNC_RECIPIENT,
};
pub use sync_journal::{
    ImportOutcome, ImportedSecret, RevertOutcome, RevertedItem, SyncDiscardParams,
    SyncDiscardResponse, SyncId, SyncImportKeysParams, SyncImportKeysResponse, SyncItem,
    SyncItemState, SyncItemStatus, SyncRevertParams, SyncRevertResponse, SyncStatusParams,
    SyncStatusResponse, SYNC_DISCARD, SYNC_IMPORT_KEYS, SYNC_REVERT, SYNC_STATUS,
};
pub use tree::{
    CaptureBudget, RewindAction, RewindConversation, RewindFile, RewoundConversation, RewoundFile,
    RewoundFileResult, SessionRewindParams, SessionRewindPreviewParams,
    SessionRewindPreviewResponse, SessionRewindResponse, SessionTreeParams, SessionTreeResponse,
    SessionTreeRow, TreeNodeId, TreePrompt, TreeRowContent, TreeTurn, TreeTurnEnd, TurnCheckpoint,
    UntrackedEffect, UntrackedEffectKind, SESSION_REWIND, SESSION_REWIND_PREVIEW, SESSION_TREE,
};
pub use worktree::{
    WorktreePruneParams, WorktreePruneResponse, WorktreeReport, WorktreeVerdict, WORKTREE_PRUNE,
};

/// A request method with typed params and result.
///
/// Implemented by the zero-sized markers this module declares, so
/// [`crate::Client::request`] can check a call's types at compile time. Each
/// pairs `NAME` with the params and result types the daemon uses for that
/// method.
pub trait Method {
    const NAME: &'static str;
    type Params: Serialize + DeserializeOwned + JsonSchema;
    type Result: Serialize + DeserializeOwned + JsonSchema;
}

/// [`HELLO`] as the daemon answers it, which [`crate::Client`] decodes
/// whole: [`HelloAnswer`], where [`Hello`] reads its [`HelloResponse`]
/// alone. The schema publishes the method once, under [`Hello`].
pub struct HelloAnswered;

impl Method for HelloAnswered {
    const NAME: &'static str = HELLO;
    type Params = HelloParams;
    type Result = HelloAnswer;
}

/// [`DAEMON_STATUS`] as the daemon answers it, which
/// [`crate::Client::request`] decodes whole: [`DaemonStatusAnswer`], where
/// [`Status`] reads its [`DaemonStatus`] alone. The schema publishes the
/// method once, under [`Status`].
pub struct StatusAnswered;

impl Method for StatusAnswered {
    const NAME: &'static str = DAEMON_STATUS;
    type Params = StatusParams;
    type Result = DaemonStatusAnswer;
}

/// [`SESSION_PROMPT`] as the daemon answers it, which
/// [`crate::Client::request`] decodes whole: [`SessionPromptAnswer`], where
/// [`SessionPrompt`] reads its [`SessionPromptResponse`] alone. The schema
/// publishes the method once, under [`SessionPrompt`].
pub struct SessionPromptAnswered;

impl Method for SessionPromptAnswered {
    const NAME: &'static str = SESSION_PROMPT;
    type Params = SessionPromptParams;
    type Result = SessionPromptAnswer;
}

/// [`SESSION_BACKGROUND_LIST`] as the daemon answers it, which
/// [`crate::Client::request`] decodes whole:
/// [`SessionBackgroundListAnswer`], where [`SessionBackgroundList`] reads
/// its [`SessionBackgroundListResponse`] alone. The schema publishes the
/// method once, under [`SessionBackgroundList`].
pub struct SessionBackgroundListAnswered;

impl Method for SessionBackgroundListAnswered {
    const NAME: &'static str = SESSION_BACKGROUND_LIST;
    type Params = SessionBackgroundListParams;
    type Result = SessionBackgroundListAnswer;
}

/// [`SESSION_MCP`] as the daemon answers it, which
/// [`crate::Client::request`] decodes whole: [`SessionMcpInventoryAnswer`],
/// where [`SessionMcp`] reads its [`SessionMcpInventory`] alone. The schema
/// publishes the method once, under [`SessionMcp`].
pub struct SessionMcpAnswered;

impl Method for SessionMcpAnswered {
    const NAME: &'static str = SESSION_MCP;
    type Params = SessionMcpParams;
    type Result = SessionMcpInventoryAnswer;
}

/// [`SESSION_MCP_RELOAD`] as the daemon answers it, which
/// [`crate::Client::request`] decodes whole: [`SessionMcpReloadAnswer`],
/// where [`SessionMcpReload`] reads its [`SessionMcpReloadResponse`] alone.
/// The schema publishes the method once, under [`SessionMcpReload`].
pub struct SessionMcpReloadAnswered;

impl Method for SessionMcpReloadAnswered {
    const NAME: &'static str = SESSION_MCP_RELOAD;
    type Params = SessionMcpReloadParams;
    type Result = SessionMcpReloadAnswer;
}

/// [`JOB_LIST`] as the daemon reads it, which [`crate::Client::request`]
/// sends whole: [`JobListQuery`], where [`JobList`] sends its
/// [`JobListParams`] alone. The schema publishes the method once, under
/// [`JobList`].
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): add follow and finished to JobListParams and remove JobListQuery and JobListQueried.
///
/// [`JobListParams`] cannot gain fields in a minor, so the query that
/// carries them travels under this marker until the major.
pub struct JobListQueried;

impl Method for JobListQueried {
    const NAME: &'static str = JOB_LIST;
    type Params = JobListQuery;
    type Result = JobListResponse;
}

/// [`SESSION_NEW`] as the daemon reads it, which [`crate::Client::request`]
/// sends whole: [`SessionNewQuery`], where [`SessionNew`] sends its
/// [`SessionNewParams`] alone. The schema publishes the method once, under
/// [`SessionNew`].
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): add runtime to SessionNewParams and remove SessionNewQuery, SessionNewQueried and Service::new_session_query.
///
/// [`SessionNewParams`] cannot gain fields in a minor, so the query that
/// carries the runtime travels under this marker until the major.
pub struct SessionNewQueried;

impl Method for SessionNewQueried {
    const NAME: &'static str = SESSION_NEW;
    type Params = SessionNewQuery;
    type Result = SessionNewResponse;
}

/// A notification the daemon sends, typed like [`Method`].
///
/// Implemented by the zero-sized markers this module declares. The daemon
/// encodes, and [`crate::Client`] decodes, most notifications with their
/// params type; one declared `as` a wire type travels as that type instead,
/// which adds keys beside the params' own: [`SessionEventNotification`]
/// travels as [`SessionEventEnvelope`], which the client decodes whole.
pub trait Notification {
    const NAME: &'static str;
    type Params: Serialize + DeserializeOwned + JsonSchema;
}

/// What [`visit`] calls for every method and notification; implemented by
/// [`crate::schema`] to publish them.
pub(crate) trait Visitor {
    /// `Params` is what the daemon reads as `M`'s params: `M::Params`, or a
    /// type that reads as it and carries more. `Wire` is what the daemon
    /// answers `M` with: `M::Result`, or a type that reads as it and
    /// carries more.
    fn method<M: Method, Params: JsonSchema, Wire: JsonSchema>(&mut self);
    /// `Wire` is what the daemon sends as `N`'s params: `N::Params`, or a
    /// type that reads as it and carries more.
    fn notification<N: Notification, Wire: JsonSchema>(&mut self);
}

/// Declares the method and notification markers and [`visit`] from one list,
/// so a method cannot exist without being published (#1657).
macro_rules! protocol {
    // The type a method's params or result, or a notification's params,
    // publishes: its own, or the wider type the daemon reads or sends
    // (`as`).
    (@wire $params:ty) => { $params };
    (@wire $params:ty, $wire:ty) => { $wire };
    (
        methods {
            $($method:ident = $method_name:ident: $params:ty $(as $params_wire:ty)? => $result:ty $(as $result_wire:ty)?,)+
        }
        notifications {
            $($notification:ident = $notification_name:ident: $notification_params:ty $(as $notification_wire:ty)?,)+
        }
    ) => {
        $(
            #[doc = concat!("Marker for [`", stringify!($method_name), "`].")]
            pub struct $method;

            impl Method for $method {
                const NAME: &'static str = $method_name;
                type Params = $params;
                type Result = $result;
            }
        )+
        $(
            #[doc = concat!("Marker for the [`", stringify!($notification_name), "`] notification.")]
            pub struct $notification;

            impl Notification for $notification {
                const NAME: &'static str = $notification_name;
                type Params = $notification_params;
            }
        )+

        /// Calls `visitor` for every method, then every notification.
        pub(crate) fn visit(visitor: &mut impl Visitor) {
            $(visitor.method::<
                $method,
                protocol!(@wire $params $(, $params_wire)?),
                protocol!(@wire $result $(, $result_wire)?),
            >();)+
            $(visitor.notification::<$notification, protocol!(@wire $notification_params $(, $notification_wire)?)>();)+
        }
    };
}

protocol! {
    methods {
        // NEXT_MAJOR(rho-protocol): add features to HelloResponse and remove HelloAnswer, HelloAnswered and Client::daemon_features.
        Hello = HELLO: HelloParams => HelloResponse as HelloAnswer,
        // NEXT_MAJOR(rho-protocol): add clients to DaemonStatus and remove DaemonStatusAnswer, StatusAnswered and Service::answer_status.
        Status = DAEMON_STATUS: StatusParams => DaemonStatus as DaemonStatusAnswer,
        Stop = DAEMON_STOP: StopParams => StopResponse,
        Restart = DAEMON_RESTART: RestartParams => RestartResponse,
        Replace = DAEMON_REPLACE: ReplaceParams => ReplaceResponse,
        // NEXT_MAJOR(rho-protocol): add runtime to SessionNewParams and remove SessionNewQuery, SessionNewQueried and Service::new_session_query.
        SessionNew = SESSION_NEW: SessionNewParams as SessionNewQuery => SessionNewResponse,
        SessionFork = SESSION_FORK: SessionForkParams => SessionForkResponse,
        // NEXT_MAJOR(rho-protocol): add message and sent_again to SessionPromptResponse and remove SessionPromptAnswer, SessionPromptAnswered and Service::answer_prompt.
        SessionPrompt = SESSION_PROMPT: SessionPromptParams => SessionPromptResponse as SessionPromptAnswer,
        SessionPromptSent = SESSION_PROMPT_SENT: SessionPromptSentParams => SessionPromptSentResponse,
        SessionCancel = SESSION_CANCEL: SessionCancelParams => SessionCancelResponse,
        SessionSteer = SESSION_STEER: SessionSteerParams => SessionSteerResponse,
        SessionUnsteer = SESSION_UNSTEER: SessionUnsteerParams => SessionUnsteerResponse,
        SessionAnswer = SESSION_ANSWER: SessionAnswerParams => SessionAnswerResponse,
        SessionAnswerQuestion = SESSION_ANSWER_QUESTION: SessionAnswerQuestionParams => SessionAnswerQuestionResponse,
        SessionAnswerQuestionByAgent = SESSION_ANSWER_QUESTION_BY_AGENT: SessionAnswerQuestionByAgentParams => SessionAnswerQuestionByAgentResponse,
        SessionHold = SESSION_HOLD: SessionHoldParams => SessionHoldResponse,
        SessionSurfaceAction = SESSION_SURFACE_ACTION: SessionSurfaceActionParams => SessionSurfaceActionResponse,
        SessionAttach = SESSION_ATTACH: SessionAttachParams => SessionAttachResponse,
        SessionObserve = SESSION_OBSERVE: SessionObserveParams => SessionAttachResponse,
        SessionDetach = SESSION_DETACH: SessionDetachParams => SessionDetachResponse,
        SessionConfigure = SESSION_CONFIGURE: SessionConfigureParams => SessionConfigureResponse,
        // NEXT_MAJOR(rho-protocol): add missing_secrets to SessionMcpServer and remove SessionMcpInventoryAnswer, SessionMcpServerAnswer, SessionMcpReloadAnswer, SessionMcpAnswered, SessionMcpReloadAnswered, Service::answer_session_mcp and Service::answer_session_mcp_reload.
        SessionMcp = SESSION_MCP: SessionMcpParams => SessionMcpInventory as SessionMcpInventoryAnswer,
        SessionMcpCatalogRead = SESSION_MCP_CATALOG: SessionMcpCatalogParams => SessionMcpCatalog,
        SessionMcpResourceRead = SESSION_MCP_RESOURCE: SessionMcpResourceParams => SessionMcpResourceResponse,
        SessionMcpComplete = SESSION_MCP_COMPLETE: SessionMcpCompleteParams => SessionMcpCompleteResponse,
        SessionMcpReload = SESSION_MCP_RELOAD: SessionMcpReloadParams => SessionMcpReloadResponse as SessionMcpReloadAnswer,
        SessionProcesses = SESSION_PROCESSES: SessionProcessesParams => SessionProcessesResponse,
        // NEXT_MAJOR(rho-protocol): add awaited to BackgroundWork and remove SessionBackgroundListAnswer, ListedSessionBackground, ListedBackgroundWork, SessionBackgroundListAnswered and Service::answer_session_background_list.
        SessionBackgroundList = SESSION_BACKGROUND_LIST: SessionBackgroundListParams => SessionBackgroundListResponse as SessionBackgroundListAnswer,
        SessionBackgroundStop = SESSION_BACKGROUND_STOP: SessionBackgroundStopParams => SessionBackgroundStopResponse,
        SessionBackgroundHold = SESSION_BACKGROUND_HOLD: SessionBackgroundHoldParams => SessionBackgroundHoldResponse,
        SessionPullRequestList = SESSION_PULL_REQUEST_LIST: SessionPullRequestListParams => SessionPullRequestListResponse,
        SessionPullRequestShow = SESSION_PULL_REQUEST_SHOW: SessionPullRequestShowParams => SessionPullRequestShowResponse,
        SessionPullRequestLink = SESSION_PULL_REQUEST_LINK: SessionPullRequestLinkParams => SessionPullRequestLinkResponse,
        SessionPullRequestUnlink = SESSION_PULL_REQUEST_UNLINK: SessionPullRequestUnlinkParams => SessionPullRequestUnlinkResponse,
        SessionInspect = SESSION_INSPECT: SessionInspectParams => SessionInspectResponse,
        SessionReportRead = SESSION_REPORT: SessionReportParams => SessionReportResponse,
        SessionTree = SESSION_TREE: SessionTreeParams => SessionTreeResponse,
        SessionRewindPreview = SESSION_REWIND_PREVIEW: SessionRewindPreviewParams => SessionRewindPreviewResponse,
        SessionRewind = SESSION_REWIND: SessionRewindParams => SessionRewindResponse,
        SessionHooksReload = SESSION_HOOKS_RELOAD: SessionHooksReloadParams => SessionHooksReloadResponse,
        SessionList = SESSION_LIST: SessionListParams => SessionListResponse,
        SessionListDetailed = SESSION_LIST_DETAILED: SessionListParams => SessionListDetailedResponse,
        SessionOwned = SESSION_OWNED: SessionOwnedParams => SessionOwnedResponse,
        SessionSearch = SESSION_SEARCH: SessionSearchParams => SessionSearchResponse,
        SessionRename = SESSION_RENAME: SessionRenameParams => SessionRenameResponse,
        SessionMarkMethod = SESSION_MARK: SessionMarkParams => SessionMarkResponse,
        SessionDelete = SESSION_DELETE: SessionDeleteParams => SessionDeleteResponse,
        // NEXT_MAJOR(rho-protocol): add follow and finished to JobListParams and remove JobListQuery and JobListQueried.
        JobList = JOB_LIST: JobListParams as JobListQuery => JobListResponse,
        WorktreePrune = WORKTREE_PRUNE: WorktreePruneParams => WorktreePruneResponse,
        RuntimeList = RUNTIME_LIST: RuntimeListParams => RuntimeListResponse,
        AuthList = AUTH_LIST: AuthListParams => AuthListResponse,
        AuthKey = AUTH_KEY: AuthKeyParams => AuthKeyResponse,
        AuthLogout = AUTH_LOGOUT: AuthLogoutParams => AuthLogoutResponse,
        AuthLogin = AUTH_LOGIN: AuthLoginParams => AuthLoginResponse,
        AuthLoginCancel = AUTH_LOGIN_CANCEL: AuthLoginCancelParams => AuthLoginCancelResponse,
        AuthChooseStore = AUTH_CHOOSE_STORE: AuthChooseStoreParams => AuthChooseStoreResponse,
        ConfigSchemaMethod = CONFIG_SCHEMA: ConfigSchemaParams => ConfigSchema,
        ConfigRegister = CONFIG_REGISTER: ConfigRegisterParams => ConfigRegisterResponse,
        ConfigGet = CONFIG_GET: ConfigGetParams => ConfigGetResponse,
        ConfigSet = CONFIG_SET: ConfigSetParams => ConfigSetResponse,
        ConfigTableGet = CONFIG_TABLE_GET: ConfigTableGetParams => ConfigTableGetResponse,
        ConfigTableSet = CONFIG_TABLE_SET: ConfigTableSetParams => ConfigTableSetResponse,
        ModelListMethod = MODEL_LIST: ModelListParams => ModelList,
        ModelRefresh = MODEL_REFRESH: ModelRefreshParams => ModelRefreshResponse,
        McpList = MCP_LIST: McpListParams => McpListResponse,
        McpConfigGet = MCP_CONFIG_GET: McpConfigGetParams => McpConfigGetResponse,
        McpConfigSet = MCP_CONFIG_SET: McpConfigSetParams => McpConfigSetResponse,
        McpSecretSet = MCP_SECRET_SET: McpSecretSetParams => McpSecretSetResponse,
        McpProbe = MCP_PROBE: McpProbeParams => McpProbeResponse,
        McpSecretDelete = MCP_SECRET_DELETE: McpSecretDeleteParams => McpSecretDeleteResponse,
        HooksList = HOOKS_LIST: HooksListParams => HooksListResponse,
        HooksFileGet = HOOKS_FILE_GET: HooksFileGetParams => HooksFileGetResponse,
        HooksFileSet = HOOKS_FILE_SET: HooksFileSetParams => HooksFileSetResponse,
        HooksConfigGet = HOOKS_CONFIG_GET: HooksConfigGetParams => HooksConfigGetResponse,
        HooksConfigSet = HOOKS_CONFIG_SET: HooksConfigSetParams => HooksConfigSetResponse,
        PluginsList = PLUGINS_LIST: PluginsListParams => PluginsListResponse,
        PluginsInstall = PLUGINS_INSTALL: PluginsInstallParams => PluginsInstallResponse,
        PluginsUpdate = PLUGINS_UPDATE: PluginsUpdateParams => PluginsUpdateResponse,
        PluginsSetEnabled = PLUGINS_SET_ENABLED: PluginsSetEnabledParams => PluginsSetEnabledResponse,
        PluginsRemove = PLUGINS_REMOVE: PluginsRemoveParams => PluginsRemoveResponse,
        SyncRecipient = SYNC_RECIPIENT: SyncRecipientParams => SyncRecipientResponse,
        SyncExport = SYNC_EXPORT: SyncExportParams => SyncExportResponse,
        SyncCompare = SYNC_COMPARE: SyncCompareParams => SyncCompareResponse,
        SyncImportKeys = SYNC_IMPORT_KEYS: SyncImportKeysParams => SyncImportKeysResponse,
        SyncStatus = SYNC_STATUS: SyncStatusParams => SyncStatusResponse,
        SyncRevert = SYNC_REVERT: SyncRevertParams => SyncRevertResponse,
        SyncDiscard = SYNC_DISCARD: SyncDiscardParams => SyncDiscardResponse,
        BrowserWatch = BROWSER_WATCH: BrowserWatchParams => BrowserWatchResponse,
        BrowserFrameAck = BROWSER_FRAME_ACK: BrowserFrameAckParams => BrowserFrameAckResponse,
        BrowserUnwatch = BROWSER_UNWATCH: BrowserUnwatchParams => BrowserUnwatchResponse,
        BrowserInputMethod = BROWSER_INPUT: BrowserInputParams => BrowserInputResponse,
        BrowserNavigate = BROWSER_NAVIGATE: BrowserNavigateParams => BrowserNavigateResponse,
        BrowserTabMethod = BROWSER_TAB: BrowserTabParams => BrowserTabResponse,
        BrowserControl = BROWSER_CONTROL: BrowserControlParams => BrowserControlResponse,
        BrowserClose = BROWSER_CLOSE: BrowserCloseParams => BrowserCloseResponse,
    }
    notifications {
        // NEXT_MAJOR(rho-protocol): add an optional unix-ms at field to SessionEventParams and remove SessionEventEnvelope.
        SessionEventNotification = SESSION_EVENT: SessionEventParams as SessionEventEnvelope,
        SessionDetachedNotification = SESSION_DETACHED: SessionDetachedParams,
        AuthLoginPromptNotification = AUTH_LOGIN_PROMPT: AuthLoginPromptParams,
        AuthLoginFinishedNotification = AUTH_LOGIN_FINISHED: AuthLoginFinishedParams,
        ConfigChangedNotification = CONFIG_CHANGED: ConfigChangedParams,
        ModelChangedNotification = MODEL_CHANGED: ModelList,
        JobChangedNotification = JOB_CHANGED: JobChangedParams,
        DaemonStoppingNotification = DAEMON_STOPPING: DaemonStoppingParams,
        BrowserFrameNotification = BROWSER_FRAME: BrowserFrameParams,
    }
}
