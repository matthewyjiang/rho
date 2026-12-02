//! The protocol between the Rho daemon and its frontends.
//!
//! Frontends (the Rho TUI, rho-ui, the `rho acp` adapter, MCP) talk to the
//! per-user Rho daemon over newline-delimited JSON-RPC 2.0. This crate owns
//! that wire contract and has no dependency on `rho-sdk`, so SDK majors never
//! break a frontend build.
//!
//! # Connection lifecycle
//!
//! 1. The client sends [`methods::HELLO`] with its [`PROTOCOL_VERSION`].
//!    Any other request first gets [`ErrorCode::HandshakeRequired`].
//! 2. The daemon accepts a compatible version
//!    ([`ProtocolVersion::is_compatible_with`]), or replies
//!    [`ErrorCode::VersionMismatch`] with a [`VersionMismatch`] saying which
//!    side to change and, for a client newer than the daemon, what
//!    restarting the daemon would cost ([`RestartCost`]). It accepts a
//!    client of another build ([`BuildId`]) that speaks its version, and
//!    answers with a [`BuildSkew`] that says requests may fail and what a
//!    restart would cost.
//! 3. The client sends requests such as [`methods::DAEMON_STATUS`]. The
//!    daemon serves them concurrently and answers each one when it completes,
//!    so responses can arrive out of order; each carries its request's id.
//!    Requests also run concurrently: send one that depends on another only
//!    after that one's response arrives.
//! 4. When the client stops sending or the daemon shuts down, the daemon
//!    answers every request it has already read, then closes the connection.
//!
//! # Events
//!
//! A client follows a session by attaching to it ([`methods::SESSION_ATTACH`]).
//! The daemon then sends the session's events as
//! [`methods::SESSION_EVENT`] notifications, each numbered with its
//! [`Seq`] in the session's [`StreamId`]. A client that reattaches with its
//! [`Cursor`] resumes after the last event it saw, or is reset to the
//! session's saved transcript when the daemon no longer buffers that point
//! (#1657). A client that only reads a session observes it instead
//! ([`methods::SESSION_OBSERVE`]), which follows a loaded session the same
//! way but never loads one. A tool call's events carry the card Rho's TUI draws for it, in
//! the types of [`display`].
//!
//! A client signs the daemon in with a provider's interactive login through
//! [`methods::AUTH_LOGIN`]: the login runs in the daemon, which relays its
//! prompt and end to that client as notifications on the connection that
//! started it, and cancels it when that connection closes (#1662).
//!
//! [`Client`] implements the frontend side, with daemon notifications on its
//! [`Notifications`]; [`serve_connection`] implements the daemon side around a
//! [`Service`], which publishes events through [`subscription()`]. A client
//! that reads each session event's time and a card's typed notification
//! opts in with [`Notifications::with_session_event_envelopes`], and then
//! receives [`DaemonNotification::SessionEventEnvelope`] instead of
//! [`DaemonNotification::SessionEvent`].
//!
//! # Finding the daemon
//!
//! Each rho home has one daemon, listening where [`DaemonEndpoint::locate`]
//! says. [`LocalDaemon`] connects a frontend to it, and starts it with
//! `rho daemon start` when none runs, as the `rho` CLI does.
//!
//! A browser can reach neither a socket nor a program, so on wasm the crate
//! has no `LocalDaemon` or `DaemonEndpoint`. A frontend there brings its own
//! stream, such as a WebSocket that a native server relays to the daemon,
//! and runs the client's I/O on its own executor
//! ([`Client::handshake_with_io`]).
//!
//! # Methods
//!
//! [`methods`] lists every method with its params and result types. A
//! session's turn runs in the daemon and outlives the connection that
//! started it; a client that reconnects follows it through
//! [`methods::JOB_LIST`].
//!
//! # Versioning
//!
//! [`PROTOCOL_VERSION`] is independent of this crate's version. While its
//! major is 0 the protocol is unstable: every change to the wire raises the
//! minor, and a client and daemon work together only when both numbers
//! match. From major 1 on, a protocol minor only adds optional fields,
//! methods, notifications, capabilities, error codes, and values of enums
//! that read unknown values as `Unknown`; receivers ignore fields they do
//! not know. [`schema::document`] is the protocol as JSON Schema, committed
//! as `schema/protocol.json`, and CI holds the protocol to these rules: each
//! change while the major is 0, and each release against the last one's
//! from major 1 on.

mod browser_relay;
mod build_id;
mod client;
mod declared;
pub mod display;
#[cfg(not(target_family = "wasm"))]
mod endpoint;
mod error;
mod forward;
mod frame_stream;
mod jsonrpc;
#[cfg(not(target_family = "wasm"))]
mod local_daemon;
#[cfg(windows)]
mod local_daemon_pipe;
mod login_relay;
pub mod methods;
pub mod schema;
mod server;
mod server_browser;
mod server_calls;
mod server_codec;
mod server_connection;
mod server_outbox;
mod server_read;
mod server_route;
mod server_settings;
mod server_streams;
mod server_sync;
mod subscription;
mod transport;
mod version;

pub use browser_relay::{browser_frames, BrowserFrameSender, BrowserFrames, FrameRefused};
pub use build_id::BuildId;
pub use client::{Client, ClientError, DaemonNotification, Notifications};
#[cfg(not(target_family = "wasm"))]
pub use endpoint::{DaemonEndpoint, SocketPathTooLong};
pub use error::ErrorCode;
pub use forward::{ConfigWatch, JobWatch, ModelWatch};
pub use frame_stream::{frame_channel, FrameReceiver, FrameSender, FrameStream, FrameStreamClosed};
pub use jsonrpc::{
    FrameError, Message, MessageReader, MessageWriter, Notification, ParseError, Request,
    RequestId, Response, RpcError, MAX_LINE_BYTES,
};
#[cfg(not(target_family = "wasm"))]
pub use local_daemon::{LocalDaemon, LocalDaemonError};
pub use login_relay::{login_relay, LoginRelay, LoginStream};
pub use methods::DaemonStatusAnswer;
pub use methods::{
    AgentNotForSessions, AgentRuntime, EngineUnsupported, RuntimeInfo, RuntimeListParams,
    RuntimeListResponse, RuntimeModels, SessionCapability, SessionCapabilityStatus,
    SessionNewQuery, RUNTIME_LIST,
};
pub use methods::{
    AnswerStop, ApprovalAsk, ApprovalSource, Ask, AuthKeyParams, AuthKeyResponse, AuthLogoutParams,
    AuthLogoutResponse, Budget, CacheWarmProgress, CardTone, ChildInfo, ChildRole, Choice,
    ClientCapability, ClientEnvironment, ClientHello, ClientInfo, ClientRole, CompactionCounts,
    CompactionId, CompactionStatus, CompactionTrigger, ContentBlock, Cursor, DaemonEnding,
    DaemonFeature, DaemonInfo, DaemonStatus, DaemonStoppingParams, DefaultAnswer, DefaultStyle,
    DetachReason, EnvironmentOverride, FinishedJobs, GrantAccess, GrantWorkspaces, HelloAnswer,
    HelloParams, HelloResponse, IdempotencyKey, InputAnswer, InputAsker, InputRequest,
    InputRequestId, InputTimeout, JobChangedParams, JobId, JobKind, JobListParams, JobListQuery,
    JobListResponse, JobLive, JobState, JobSummary, JobUsage, Location, MessageId, Operation,
    PathScope, PendingUpgrade, PermissionMode, PlanApprovalAsk, PlanEntry, PlanStatus,
    ProjectTrustMismatch, PromptAuthor, Question, QuestionAnswer, QuestionAsk, QueuePlace,
    ReplaceParams, ReplaceResponse, Replay, Resolution, RestartParams, RestartResponse,
    RetryReason, SecretAsk, SecretDestination, SecretValue, Selection, Seq, SessionActivity,
    SessionAnswerParams, SessionAnswerQuestionByAgentParams, SessionAnswerQuestionByAgentResponse,
    SessionAnswerQuestionParams, SessionAnswerQuestionResponse, SessionAnswerResponse,
    SessionAttachParams, SessionAttachResponse, SessionCancelParams, SessionCancelResponse,
    SessionControlAction, SessionDetachParams, SessionDetachResponse, SessionDetachedParams,
    SessionEvent, SessionEventEnvelope, SessionEventParams, SessionForkParams, SessionForkResponse,
    SessionGrant, SessionHoldParams, SessionHoldResponse, SessionId, SessionNewParams,
    SessionNewResponse, SessionObserveParams, SessionPromptAnswer, SessionPromptParams,
    SessionPromptResponse, SessionPromptSentParams, SessionPromptSentResponse, SessionRef,
    SessionSteerParams, SessionSteerResponse, SessionUnsteerParams, SessionUnsteerResponse,
    SessionWorktree, StatusParams, SteerId, StopParams, StopResponse, StreamId, ToolCallId,
    ToolCallUpdate, ToolContent, ToolKind, ToolStatus, TurnError, TurnErrorKind, TurnId,
    TurnOutcome, UncheckedKey, UncheckedReason, UnsteerOutcome, SESSION_ANSWER,
    SESSION_ANSWER_QUESTION, SESSION_ANSWER_QUESTION_BY_AGENT, SESSION_HOLD,
};
pub use methods::{
    Applies, ClientName, ConfigCategory, ConfigChangedParams, ConfigError, ConfigGetParams,
    ConfigGetResponse, ConfigLayer, ConfigNamespace, ConfigRegisterParams, ConfigRegisterResponse,
    ConfigRevision, ConfigSchema, ConfigSchemaParams, ConfigSetParams, ConfigSetResponse,
    ConfigWriter, FileOnlyTable, IntegerUnit, InvalidClientName, ModelRuntime, ModelSelection,
    SettingChange, SettingChoice, SettingEntry, SettingKey, SettingKind, SettingSpec, SettingValue,
    ValueSource,
};
pub use methods::{
    AuthChooseStoreParams, AuthChooseStoreResponse, CredentialStoreKind, CredentialStoreStatus,
    StoreSelectedBy,
};
pub use methods::{
    AuthKind, AuthListParams, AuthListResponse, AuthLoginCancelParams, AuthLoginCancelResponse,
    AuthLoginFinishedParams, AuthLoginParams, AuthLoginPromptParams, AuthLoginResponse, AuthStatus,
    AuthSummary, LoginFlow, LoginId, LoginOutcome, LoginPrompt,
};
pub use methods::{
    BackgroundItem, BackgroundStatus, BackgroundWork, ListedBackgroundWork,
    ListedSessionBackground, SessionBackground, SessionBackgroundHoldParams,
    SessionBackgroundHoldResponse, SessionBackgroundListAnswer, SessionBackgroundListParams,
    SessionBackgroundListResponse, SessionBackgroundStopParams, SessionBackgroundStopResponse,
    SubagentRef, SESSION_BACKGROUND_HOLD, SESSION_BACKGROUND_LIST, SESSION_BACKGROUND_STOP,
};
pub use methods::{
    BranchLookup, BranchPullRequest, LinkedPullRequest, ListedSessionPullRequests,
    PullRequestCheck, PullRequestCheckStatus, PullRequestDetail, PullRequestId,
    PullRequestLinkOrigin, PullRequestMergeMethod, PullRequestMergeable, PullRequestPost,
    PullRequestRead, PullRequestReview, PullRequestRollup, PullRequestState, PullRequestSummary,
    PullRequestTarget, PullRequestThread, PullRequestThreadState, PullRequestTrouble,
    PullRequestVerdict, SessionPullRequestLinkParams, SessionPullRequestLinkResponse,
    SessionPullRequestListParams, SessionPullRequestListResponse, SessionPullRequestShowParams,
    SessionPullRequestShowResponse, SessionPullRequestUnlinkParams,
    SessionPullRequestUnlinkResponse, SessionPullRequests, SESSION_PULL_REQUEST_LINK,
    SESSION_PULL_REQUEST_LIST, SESSION_PULL_REQUEST_SHOW, SESSION_PULL_REQUEST_UNLINK,
};
pub use methods::{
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
pub use methods::{
    CaptureBudget, RewindAction, RewindConversation, RewindFile, RewoundConversation, RewoundFile,
    RewoundFileResult, SessionRewindParams, SessionRewindPreviewParams,
    SessionRewindPreviewResponse, SessionRewindResponse, SessionTreeParams, SessionTreeResponse,
    SessionTreeRow, TreeNodeId, TreePrompt, TreeRowContent, TreeTurn, TreeTurnEnd, TurnCheckpoint,
    UntrackedEffect, UntrackedEffectKind, SESSION_REWIND, SESSION_REWIND_PREVIEW, SESSION_TREE,
};
pub use methods::{
    ChildThreads, IdleWake, McpServer, SecretAsks, SecretMap, SessionPart, SessionSetup, SignIn,
    Surfaces, SystemPrompt, SystemPromptMode,
};
pub use methods::{
    ClaudeCliModel, ModelList, ModelListKind, ModelListParams, ModelListRefresh,
    ModelRefreshOutcome, ModelRefreshParams, ModelRefreshResponse, ModelRefreshTarget,
};
pub use methods::{
    CommandAudience, CommandKind, FastModeOptions, ModelChoice, ModelOptions, ModelRef,
    PermissionModeOptions, ReasoningLevel, ReasoningOptions, SessionChange, SessionCommand,
    SessionConfigureParams, SessionConfigureResponse, SessionOptions, StartedSessionDefaults,
    SESSION_CONFIGURE,
};
pub use methods::{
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
pub use methods::{
    CompareState, ConfigTable, ConfigTableGetParams, ConfigTableGetResponse, ConfigTableSetParams,
    ConfigTableSetResponse, SealRecipient, SealSuite, SealedSecrets, SecretComparison, SecretItem,
    SyncCompareParams, SyncCompareResponse, SyncExportParams, SyncExportResponse,
    SyncRecipientParams, SyncRecipientResponse, TableChange, TableEntry, CONFIG_TABLE_GET,
    CONFIG_TABLE_SET, SYNC_COMPARE, SYNC_EXPORT, SYNC_RECIPIENT,
};
pub use methods::{
    ConfiguredMcpServer, McpListParams, McpListResponse, McpSeenOutcome, McpServerSeen,
    McpServerSource, McpTransport, MCP_LIST,
};
pub use methods::{
    DeleteWork, DetailedSessionSummary, ExcerptRole, OwnedAs, OwnedSession, SearchExcerpt,
    SearchLocation, SessionDeleteParams, SessionDeleteResponse, SessionListDetailedResponse,
    SessionListParams, SessionListResponse, SessionOwnedParams, SessionOwnedResponse,
    SessionRenameParams, SessionRenameResponse, SessionSearchHit, SessionSearchParams,
    SessionSearchResponse, SessionSummary, SESSION_DELETE, SESSION_LIST, SESSION_LIST_DETAILED,
    SESSION_OWNED, SESSION_RENAME, SESSION_SEARCH,
};
pub use methods::{
    HookConfigChange, HookConfigEntry, HooksConfigGetParams, HooksConfigGetResponse,
    HooksConfigScope, HooksConfigSetParams, HooksConfigSetResponse, HOOKS_CONFIG_GET,
    HOOKS_CONFIG_SET,
};
pub use methods::{
    HooksFile, HooksFileScope, HooksFileStatus, HooksListParams, HooksListResponse,
    HooksProjectTrust, HOOKS_LIST,
};
pub use methods::{
    HooksFileGetParams, HooksFileGetResponse, HooksFileSetParams, HooksFileSetResponse,
    HOOKS_FILE_GET, HOOKS_FILE_SET,
};
pub use methods::{
    HooksReloadOutcome, SessionHooksReloadParams, SessionHooksReloadResponse, SESSION_HOOKS_RELOAD,
};
pub use methods::{
    ImportOutcome, ImportedSecret, RevertOutcome, RevertedItem, SyncDiscardParams,
    SyncDiscardResponse, SyncId, SyncImportKeysParams, SyncImportKeysResponse, SyncItem,
    SyncItemState, SyncItemStatus, SyncRevertParams, SyncRevertResponse, SyncStatusParams,
    SyncStatusResponse, SYNC_DISCARD, SYNC_IMPORT_KEYS, SYNC_REVERT, SYNC_STATUS,
};
pub use methods::{
    McpConfigGetParams, McpConfigGetResponse, McpConfigSetParams, McpConfigSetResponse, McpSecret,
    McpSecretKind, McpSecretSlot, McpServerChange, McpServerEntry, SecretSource, MCP_CONFIG_GET,
    MCP_CONFIG_SET,
};
pub use methods::{
    McpProbeDraft, McpProbeOutcome, McpProbeParams, McpProbeResponse, McpProbeSecret,
    McpProbeServer, MCP_PROBE,
};
pub use methods::{
    McpSecretDeleteParams, McpSecretDeleteResponse, McpSecretSetParams, McpSecretSetResponse,
    MCP_SECRET_DELETE, MCP_SECRET_SET,
};
pub use methods::{
    NewSessionMark, SessionMark, SessionMarkParams, SessionMarkResponse, SESSION_MARK,
};
pub use methods::{
    Plugin, PluginConflict, PluginInstallSource, PluginScope, PluginSource, PluginStatus,
    PluginTarget, PluginUpdate, PluginUpdateOutcome, PluginsInstallParams, PluginsInstallResponse,
    PluginsListParams, PluginsListResponse, PluginsRemoveParams, PluginsRemoveResponse,
    PluginsSetEnabledParams, PluginsSetEnabledResponse, PluginsUpdateParams, PluginsUpdateResponse,
    PLUGINS_INSTALL, PLUGINS_LIST, PLUGINS_REMOVE, PLUGINS_SET_ENABLED, PLUGINS_UPDATE,
};
pub use methods::{
    ProcessChunk, ProcessOutput, ProcessOutputParams, ProcessState, ProcessStream, SessionProcess,
    SessionProcessesParams, SessionProcessesResponse, SESSION_PROCESSES,
};
pub use methods::{
    SessionMcpCatalog, SessionMcpCatalogParams, SessionMcpCompleteParams,
    SessionMcpCompleteResponse, SessionMcpPrompt, SessionMcpPromptArgument, SessionMcpResource,
    SessionMcpResourceContent, SessionMcpResourceParams, SessionMcpResourceResponse,
    SESSION_MCP_CATALOG, SESSION_MCP_COMPLETE, SESSION_MCP_RESOURCE,
};
pub use methods::{
    SessionMcpInventory, SessionMcpMode, SessionMcpParams, SessionMcpServer, SessionMcpStatus,
    SESSION_MCP,
};
pub use methods::{SessionMcpInventoryAnswer, SessionMcpReloadAnswer, SessionMcpServerAnswer};
pub use methods::{
    SessionMcpReloadOutcome, SessionMcpReloadParams, SessionMcpReloadResponse, SESSION_MCP_RELOAD,
};
pub use methods::{
    SessionSurfaceActionParams, SessionSurfaceActionResponse, SESSION_SURFACE_ACTION,
};
pub use methods::{
    WorktreePruneParams, WorktreePruneResponse, WorktreeReport, WorktreeVerdict, WORKTREE_PRUNE,
};
pub use server::Service;
pub use server_connection::{serve_connection, CLOSE_GRACE};
pub use server_settings::SettingsService;
pub use subscription::{
    subscription, subscription_of, Published, Publisher, StreamEvent, Subscription,
};
pub use transport::CloseOnShutdown;
pub use version::{
    BuildSkew, ProtocolVersion, RestartCost, VersionFix, VersionMismatch, PROTOCOL_VERSION,
};
