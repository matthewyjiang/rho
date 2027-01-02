//! Method and notification names and their params and result types.
//!
//! Names are `rho/<area>/<verb>`, except the connection-level `rho/hello`.
//! Params and results ignore unknown fields so a protocol minor can add
//! optional fields without breaking older peers. Ids are strings.
//!
//! | Method | Params | Result |
//! |---|---|---|
//! | [`HELLO`] | [`HelloQuery`]: [`HelloParams`], with the compression the client reads beside it | [`HelloAnswer`]: [`HelloResponse`], with the daemon's features and compression beside it |
//! | [`DAEMON_STATUS`] | [`StatusParams`] | [`DaemonStatus`] |
//! | [`DAEMON_STOP`] | [`StopParams`] | [`StopResponse`] |
//! | [`DAEMON_RESTART`] | [`RestartParams`] | [`RestartResponse`] |
//! | [`DAEMON_REPLACE`] | [`ReplaceParams`] | [`ReplaceResponse`] |
//! | [`DAEMON_UPDATE`] | [`DaemonUpdateParams`] | [`DaemonUpdateResponse`] |
//! | [`DAEMON_UPDATE_RESULT`] | [`DaemonUpdateResultParams`] | [`DaemonUpdateResult`] |
//! | [`DAEMON_UPDATE_CHECK`] | [`DaemonUpdateCheckParams`] | [`DaemonUpdateCheck`] |
//! | [`DEVICE_PAIR`] | [`DevicePairParams`] | [`DevicePairResponse`] |
//! | [`DEVICE_LIST`] | [`DeviceListParams`] | [`DeviceListResponse`] |
//! | [`DEVICE_REVOKE`] | [`DeviceRevokeParams`] | [`DeviceRevokeResponse`] |
//! | [`DEVICE_PUSH_REGISTER`] | [`DevicePushRegisterParams`] | [`DevicePushRegisterResponse`] |
//! | [`DEVICE_PUSH_UNREGISTER`] | [`DevicePushUnregisterParams`] | [`DevicePushUnregisterResponse`] |
//! | [`DEVICE_PUSH_RELOAD`] | [`DevicePushReloadParams`] | [`DevicePushReloadResponse`] |
//! | [`DEVICE_VOUCH`] | [`DeviceVouchParams`] | [`VouchedPairing`] |
//! | [`DEVICE_REVOKE_EVERYWHERE`] | [`DeviceRevokeEverywhereParams`] | [`DeviceRevokeEverywhereResponse`] |
//! | [`DEVICE_REVOKES`] | [`DeviceRevokesParams`] | [`DeviceRevokesResponse`] |
//! | [`DEVICE_REVOKES_DISMISS`] | [`DeviceRevokesDismissParams`] | [`DeviceRevokesDismissResponse`] |
//! | [`MESH_LINK_CODE`] | [`MeshLinkCodeParams`] | [`MeshLinkCodeResponse`] |
//! | [`MESH_LINK`] | [`MeshLinkParams`] | [`MeshLinkResponse`] |
//! | [`MESH_LIST`] | [`MeshListParams`] | [`MeshListResponse`] |
//! | [`MESH_UNLINK`] | [`MeshUnlinkParams`] | [`MeshUnlinkResponse`] |
//! | [`MESH_GRANT_GET`] | [`MeshGrantGetParams`] | [`MeshGrantResponse`] |
//! | [`MESH_GRANT_SET`] | [`MeshGrantSetParams`] | [`MeshGrantResponse`] |
//! | [`MESH_GRANT_UPDATE`] | [`MeshGrantUpdateParams`] | [`MeshGrantResponse`] |
//! | [`MESH_LISTEN`] | [`MeshListenParams`] | [`MeshListenResponse`] |
//! | [`MESH_RENAME`] | [`MeshRenameParams`] | [`MeshRenameResponse`] |
//! | [`MESH_PING`] | [`MeshPingParams`] | [`MeshPingResponse`] |
//! | [`MESH_UNLINKED`] | [`MeshUnlinkedParams`] | [`MeshUnlinkedResponse`] |
//! | [`MESH_GRANT_REPORT`] | [`MeshGrantReportParams`] | [`MeshGrantReportResponse`] |
//! | [`MESH_AWAY`] | [`MeshAwayParams`] | [`MeshAwayResponse`] |
//! | [`MESH_NOTICES`] | [`MeshNoticesParams`] | [`MeshNoticesResponse`] |
//! | [`MESH_DEVICE_MINT`] | [`MeshDeviceMintParams`] | [`VouchedPairing`] |
//! | [`MESH_ACCEPT_VOUCHED`] | [`MeshAcceptVouchedParams`] | [`MeshAcceptVouchedResponse`] |
//! | [`MESH_LINK_ALL`] | [`MeshLinkAllParams`] | [`MeshLinkAllResponse`] |
//! | [`MESH_VOUCH_LINK`] | [`MeshVouchLinkParams`] | [`MeshVouchLinkResponse`] |
//! | [`MESH_LINK_MINT`] | [`MeshLinkMintParams`] | [`MeshLinkCodeResponse`] |
//! | [`MESH_REMOVE_EVERYWHERE`] | [`MeshRemoveEverywhereParams`] | [`MeshRemoveEverywhereResponse`] |
//! | [`MESH_UNLINK_PEER`] | [`MeshUnlinkPeerParams`] | [`MeshUnlinkedResponse`] |
//! | [`MESH_DEVICE_REVOKE`] | [`MeshDeviceRevokeParams`] | [`MeshDeviceRevokeResponse`] |
//! | [`MESH_SHARED_EXCHANGE`] | [`SharedExchange`] | [`SharedExchange`] |
//! | [`SESSION_NEW`] | [`SessionNewQuery`]: [`SessionNewParams`], with the runtime beside it | [`SessionNewResponse`] |
//! | [`SESSION_FORK`] | [`SessionForkParams`] | [`SessionForkResponse`] |
//! | [`SESSION_PROMPT`] | [`SessionPromptQuery`]: [`SessionPromptParams`], with its sender beside it | [`SessionPromptResponse`] |
//! | [`SESSION_PROMPT_SENT`] | [`SessionPromptSentParams`] | [`SessionPromptSentResponse`] |
//! | [`SESSION_QUEUE_READ`] | [`SessionQueueMessageParams`] | [`SessionQueueReadResponse`] |
//! | [`SESSION_QUEUE_REMOVE`] | [`SessionQueueMessageParams`] | [`SessionQueueRemoveResponse`] |
//! | [`SESSION_QUEUE_SEND_NOW`] | [`SessionQueueMessageParams`] | [`SessionQueueSendNowResponse`] |
//! | [`SESSION_CANCEL`] | [`SessionCancelQuery`]: [`SessionCancelParams`], with the turn it is for beside it | [`SessionCancelResponse`] |
//! | [`SESSION_STEER`] | [`SessionSteerQuery`]: [`SessionSteerParams`], with attachments and its sender beside it | [`SessionSteerResponse`] |
//! | [`SESSION_UNSTEER`] | [`SessionUnsteerParams`] | [`SessionUnsteerResponse`] |
//! | [`SESSION_ANSWER`] | [`SessionAnswerQuery`]: [`SessionAnswerParams`], with a push's fingerprint beside it | [`SessionAnswerResponse`] |
//! | [`SESSION_ANSWER_QUESTION`] | [`SessionAnswerQuestionParams`] | [`SessionAnswerQuestionResponse`] |
//! | [`SESSION_ANSWER_QUESTION_BY_AGENT`] | [`SessionAnswerQuestionByAgentParams`] | [`SessionAnswerQuestionByAgentResponse`] |
//! | [`SESSION_CONTROL_ACT`] | [`SessionControlActParams`] | [`SessionControlActResponse`] |
//! | [`SESSION_HOLD`] | [`SessionHoldParams`] | [`SessionHoldResponse`] |
//! | [`SESSION_SURFACE_ACTION`] | [`SessionSurfaceActionParams`] | [`SessionSurfaceActionResponse`] |
//! | [`SESSION_ATTACH`] | [`SessionAttachQuery`]: [`SessionAttachParams`], with an entry cursor, a window and a tool output deferral beside it | [`SessionAttachAnswer`]: [`SessionAttachResponse`], with where the replay resumed and what it left out beside it |
//! | [`SESSION_OBSERVE`] | [`SessionObserveQuery`]: [`SessionObserveParams`], with an entry cursor, a window and a tool output deferral beside it | [`SessionAttachAnswer`] |
//! | [`SESSION_EXPORT_BEGIN`] | [`SessionExportBeginParams`] | [`SessionExportBeginResponse`] |
//! | [`SESSION_EXPORT_READ`] | [`SessionExportReadParams`] | [`SessionExportReadResponse`] |
//! | [`SESSION_EXPORT_CLOSE`] | [`SessionExportCloseParams`] | [`SessionExportCloseResponse`] |
//! | [`SESSION_HISTORY`] | [`SessionHistoryParams`] | [`SessionHistoryResponse`] |
//! | [`SESSION_TOOL_OUTPUT`] | [`SessionToolOutputParams`] | [`SessionToolOutputResponse`] |
//! | [`SESSION_DETACH`] | [`SessionDetachParams`] | [`SessionDetachResponse`] |
//! | [`SESSION_MCP`] | [`SessionMcpParams`] | [`SessionMcpInventory`] |
//! | [`SESSION_MCP_CATALOG`] | [`SessionMcpCatalogParams`] | [`SessionMcpCatalog`] |
//! | [`SESSION_MCP_RESOURCE`] | [`SessionMcpResourceParams`] | [`SessionMcpResourceResponse`] |
//! | [`SESSION_MCP_COMPLETE`] | [`SessionMcpCompleteParams`] | [`SessionMcpCompleteResponse`] |
//! | [`SESSION_PROCESSES`] | [`SessionProcessesParams`] | [`SessionProcessesResponse`] |
//! | [`SESSION_BACKGROUND_LIST`] | [`SessionBackgroundListParams`] | [`SessionBackgroundListResponse`] |
//! | [`SESSION_BACKGROUND_STOP`] | [`SessionBackgroundStopParams`] | [`SessionBackgroundStopResponse`] |
//! | [`SESSION_BACKGROUND_HOLD`] | [`SessionBackgroundHoldParams`] | [`SessionBackgroundHoldResponse`] |
//! | [`SESSION_BACKGROUND_ENDED`] | [`SessionBackgroundEndedParams`] | [`SessionBackgroundEndedResponse`] |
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
//! | [`SESSION_COMMANDS_REFRESH`] | [`SessionCommandsRefreshParams`] | [`SessionCommandsRefreshResponse`] |
//! | [`SESSION_CONFIGURE`] | [`SessionConfigureParams`] | [`SessionConfigureResponse`] |
//! | [`SESSION_STARTED_INHERIT`] | [`SessionStartedInheritParams`] | [`SessionStartedInheritResponse`] |
//! | [`SESSION_LIST`] | [`SessionListParams`] | [`SessionListResponse`] |
//! | [`SESSION_LIST_DETAILED`] | [`SessionListParams`] | [`SessionListDetailedResponse`] |
//! | [`SESSION_OWNED`] | [`SessionOwnedParams`] | [`SessionOwnedResponse`] |
//! | [`SESSION_SEARCH`] | [`SessionSearchParams`] | [`SessionSearchResponse`] |
//! | [`SESSION_EVIDENCE`] | [`SessionEvidenceParams`] | [`SessionEvidenceResponse`] |
//! | [`SESSION_RENAME`] | [`SessionRenameParams`] | [`SessionRenameResponse`] |
//! | [`SESSION_MARK`] | [`SessionMarkParams`] | [`SessionMarkResponse`] |
//! | [`SESSION_PLACE`] | [`SessionPlaceParams`] | [`SessionPlaceResponse`] |
//! | [`SESSION_SEEN`] | [`SessionSeenParams`] | [`SessionSeenResponse`] |
//! | [`SESSION_DELETE`] | [`SessionDeleteParams`] | [`SessionDeleteResponse`] |
//! | [`JOB_LIST`] | [`JobListQuery`]: [`JobListParams`], with whether to follow beside it | [`JobListResponse`] |
//! | [`WORKTREE_PRUNE`] | [`WorktreePruneParams`] | [`WorktreePruneResponse`] |
//! | [`WORKTREE_LIST`] | [`WorktreeListParams`] | [`WorktreeListResponse`] |
//! | [`WORKTREE_DELETE`] | [`WorktreeDeleteParams`] | [`WorktreeDeleteResponse`] |
//! | [`TRIGGERS_LIST`] | [`TriggersListParams`] | [`TriggerList`] |
//! | [`TRIGGERS_SAVE`] | [`TriggersSaveParams`] | [`TriggersSaveResponse`] |
//! | [`TRIGGERS_REMOVE`] | [`TriggersRemoveParams`] | [`TriggersRemoveResponse`] |
//! | [`TRIGGERS_PAUSE`] | [`TriggersPauseParams`] | [`TriggersPauseResponse`] |
//! | [`TRIGGERS_RUN`] | [`TriggersRunParams`] | [`TriggerRunAnswer`] |
//! | [`BOT_GET`] | [`BotGetParams`] | [`BotState`] |
//! | [`BOT_ADD`] | [`BotAddParams`] | [`BotState`] |
//! | [`BOT_SET`] | [`BotSetParams`] | [`BotSetResponse`] |
//! | [`BOT_OPEN`] | [`BotOpenParams`] | [`BotOpenResponse`] |
//! | [`BOT_DISCORD_ADD`] | [`BotDiscordAddParams`] | [`BotState`] |
//! | [`BOT_REMOVAL`] | [`BotRemovalParams`] | [`BotRemoval`] |
//! | [`BOT_DISCORD_REMOVE`] | [`BotDiscordRemoveParams`] | [`BotChangeResponse`] |
//! | [`BOT_REMOVE`] | [`BotRemoveParams`] | [`BotChangeResponse`] |
//! | [`BOT_CHANNELS`] | [`BotChannelsParams`] | [`BotChannelsResponse`] |
//! | [`BOT_CHANNEL_ADD`] | [`BotChannelParams`] | [`BotChangeResponse`] |
//! | [`BOT_CHANNEL_OPEN`] | [`BotChannelParams`] | [`BotChannelOpenResponse`] |
//! | [`BOT_CHANNEL_REMOVE`] | [`BotChannelParams`] | [`BotChangeResponse`] |
//! | [`BOT_CHANNEL_WRITERS`] | [`BotChannelParams`] | [`BotChannelWritersResponse`] |
//! | [`BOT_CHANNEL_LEAD`] | [`BotChannelLeadParams`] | [`BotChannelLeadResponse`] |
//! | [`BOT_CHANNEL_LEVEL`] | [`BotChannelLevelParams`] | [`BotChangeResponse`] |
//! | [`BOT_CHANNEL_WORK_APPROVAL`] | [`BotChannelWorkApprovalParams`] | [`BotChangeResponse`] |
//! | [`BOT_CHANNEL_POST_APPROVAL`] | [`BotChannelWorkApprovalParams`] | [`BotChangeResponse`] |
//! | [`BOT_CHANNEL_DEFAULT_MODE`] | [`BotChannelDefaultModeParams`] | [`BotChangeResponse`] |
//! | [`BOT_CHANNEL_SHELL_ACCESS`] | [`BotChannelShellAccessParams`] | [`BotChannelShellAccessResponse`] |
//! | [`BOT_CHANNEL_WEB_ACCESS`] | [`BotChannelWebAccessParams`] | [`BotChangeResponse`] |
//! | [`BOT_CHANNEL_CAN_READ`] | [`BotChannelCanReadParams`] | [`BotChangeResponse`] |
//! | [`BOT_LINKED_FOLDER`] | [`BotLinkedFolderParams`] | [`BotLinkedFolderResponse`] |
//! | [`BOT_LINKED_READ`] | [`BotLinkedReadParams`] | [`BotLinkedReadResponse`] |
//! | [`RUNTIME_LIST`] | [`RuntimeListParams`] | [`RuntimeListResponse`] |
//! | [`RUNTIME_INSTALL`] | [`RuntimeInstallParams`] | [`RuntimeInstallResponse`] |
//! | [`RUNTIME_LOGOUT`] | [`RuntimeLogoutParams`] | [`RuntimeLogoutResponse`] |
//! | [`RUNTIME_SIGN_IN_STATUS`] | [`RuntimeSignInStatusParams`] | [`RuntimeSignInStatusResponse`] |
//! | [`RUNTIME_LOGIN`] | [`RuntimeLoginParams`] | [`RuntimeLoginResponse`] |
//! | [`RUNTIME_LOGIN_CODE`] | [`RuntimeLoginCodeParams`] | [`RuntimeLoginCodeResponse`] |
//! | [`LIMITS_CLIPROXYAPI_GET`] | [`MonitorGetParams`] | [`MonitorGetResponse`] |
//! | [`LIMITS_CLIPROXYAPI_VALIDATE`] | [`MonitorValidateParams`] | [`MonitorValidateResponse`] |
//! | [`LIMITS_CLIPROXYAPI_ENABLE`] | [`MonitorEnableParams`] | [`MonitorEnableResponse`] |
//! | [`LIMITS_READ`] | [`LimitsReadParams`] | [`LimitsReadResponse`] |
//! | [`USAGE_HISTORY_READ`] | [`UsageHistoryReadParams`] | [`UsageHistoryReadResponse`] |
//! | [`PROVIDER_LIST`] | [`ProviderListParams`] | [`ProviderListResponse`] |
//! | [`PROVIDER_SETUP`] | [`ProviderSetupParams`] | [`ProviderSetupResponse`] |
//! | [`AUTH_LIST`] | [`AuthListParams`] | [`AuthListResponse`] |
//! | [`AUTH_CLIPROXYAPI_GET`] | [`CliProxyApiGetParams`] | [`CliProxyApiGetResponse`] |
//! | [`AUTH_CLIPROXYAPI_SET`] | [`CliProxyApiSetParams`] | [`CliProxyApiSetResponse`] |
//! | [`AUTH_KEY`] | [`AuthKeyParams`] | [`AuthKeyResponse`] |
//! | [`AUTH_LOGOUT`] | [`AuthLogoutParams`] | [`AuthLogoutResponse`] |
//! | [`AUTH_LOGIN`] | [`AuthLoginParams`] | [`AuthLoginResponse`] |
//! | [`AUTH_LOGIN_CANCEL`] | [`AuthLoginCancelParams`] | [`AuthLoginCancelResponse`] |
//! | [`AUTH_CHOOSE_STORE`] | [`AuthChooseStoreParams`] | [`AuthChooseStoreResponse`] |
//! | [`CONFIG_SCHEMA`] | [`ConfigSchemaParams`] | [`ConfigSchemaAnswer`]: [`ConfigSchema`], with the settings that take no cap, and the automatic ones, beside it |
//! | [`CONFIG_REGISTER`] | [`ConfigRegisterParams`] | [`ConfigRegisterResponse`] |
//! | [`CONFIG_GET`] | [`ConfigGetParams`] | [`ConfigGetResponse`] |
//! | [`CONFIG_SET`] | [`ConfigSetParams`] | [`ConfigSetResponse`] |
//! | [`CONFIG_TABLE_GET`] | [`ConfigTableGetParams`] | [`ConfigTableGetResponse`] |
//! | [`CONFIG_TABLE_SET`] | [`ConfigTableSetParams`] | [`ConfigTableSetResponse`] |
//! | [`SHARED_GET`] | [`SharedGetParams`] | [`SharedSetup`] |
//! | [`SHARED_START`] | [`SharedStartParams`] | [`SharedSetup`] |
//! | [`SHARED_STOP`] | [`SharedStopParams`] | [`SharedStopResponse`] |
//! | [`SHARED_SET`] | [`SharedSetQuery`]: [`SharedSetParams`], with the value it replaces beside it | [`SharedItem`] |
//! | [`SHARED_FOLLOW`] | [`SharedFollowParams`] | [`SharedItem`] |
//! | [`SHARED_ONLY_HERE`] | [`SharedOnlyHereParams`] | [`SharedItem`] |
//! | [`MODEL_LIST`] | [`ModelListParams`] | [`ModelList`] |
//! | [`MODEL_REFRESH`] | [`ModelRefreshParams`] | [`ModelRefreshResponse`] |
//! | [`MCP_LIST`] | [`McpListParams`] | [`McpListResponse`] |
//! | [`GUEST_CREATE`] | [`GuestCreateParams`] | [`GuestCreateResponse`] |
//! | [`GUEST_STATUS`] | [`GuestStatusParams`] | [`GuestStatusResponse`] |
//! | [`GUEST_INSTALL`] | [`GuestInstallParams`] | [`GuestInstallResponse`] |
//! | [`GUEST_REVOKE`] | [`GuestRevokeParams`] | [`GuestRevokeResponse`] |
//! | [`MCP_GET`] | [`McpGetParams`] | [`McpGetResponse`] |
//! | [`HOOKS_LIST`] | [`HooksListParams`] | [`HooksListResponse`] |
//! | [`HOOKS_FILE_GET`] | [`HooksFileGetParams`] | [`HooksFileGetResponse`] |
//! | [`HOOKS_FILE_SET`] | [`HooksFileSetParams`] | [`HooksFileSetResponse`] |
//! | [`HOOKS_CONFIG_GET`] | [`HooksConfigGetParams`] | [`HooksConfigGetResponse`] |
//! | [`HOOKS_CONFIG_SET`] | [`HooksConfigSetParams`] | [`HooksConfigSetResponse`] |
//! | [`HOOKS_TRUST_SET`] | [`HooksTrustSetParams`] | [`HooksTrustSetResponse`] |
//! | [`INSTRUCTIONS_FILE_GET`] | [`InstructionsFileGetParams`] | [`InstructionsFileGetResponse`] |
//! | [`INSTRUCTIONS_FILE_SET`] | [`InstructionsFileSetParams`] | [`InstructionsFileSetResponse`] |
//! | [`MODEL_PROMPTS_LIST`] | [`ModelPromptsListParams`] | [`ModelPromptsListResponse`] |
//! | [`MODEL_PROMPTS_FILE_SET`] | [`ModelPromptsFileSetParams`] | [`ModelPromptsFileSetResponse`] |
//! | [`MODEL_PROMPTS_FILE_DELETE`] | [`ModelPromptsFileDeleteParams`] | [`ModelPromptsFileDeleteResponse`] |
//! | [`PROMPT_TEMPLATES_LIST`] | [`PromptTemplatesListParams`] | [`PromptTemplatesListResponse`] |
//! | [`PROMPT_TEMPLATES_FILE_SET`] | [`PromptTemplatesFileSetParams`] | [`PromptTemplatesFileSetResponse`] |
//! | [`PROMPT_TEMPLATES_FILE_DELETE`] | [`PromptTemplatesFileDeleteParams`] | [`PromptTemplatesFileDeleteResponse`] |
//! | [`SKILLS_LIST`] | [`SkillsListParams`] | [`SkillsListResponse`] |
//! | [`SKILLS_FILE_GET`] | [`SkillsFileGetParams`] | [`SkillsFileGetResponse`] |
//! | [`SKILLS_FILE_SET`] | [`SkillsFileSetParams`] | [`SkillsFileSetResponse`] |
//! | [`SKILLS_DELETE`] | [`SkillsDeleteParams`] | [`SkillsDeleteResponse`] |
//! | [`AGENTS_LIST`] | [`AgentsListParams`] | [`AgentsListResponse`] |
//! | [`AGENTS_MODEL_SET`] | [`AgentsModelSetParams`] | [`AgentsModelSetResponse`] |
//! | [`AGENTS_FILE_GET`] | [`AgentsFileGetParams`] | [`AgentsFileGetResponse`] |
//! | [`AGENTS_FILE_SET`] | [`AgentsFileSetParams`] | [`AgentsFileSetResponse`] |
//! | [`AGENTS_FILE_DELETE`] | [`AgentsFileDeleteParams`] | [`AgentsFileDeleteResponse`] |
//! | [`EXTENSIONS_LIST`] | [`ExtensionsListParams`] | [`ExtensionsListResponse`] |
//! | [`EXTENSIONS_PREPARE`] | [`ExtensionsPrepareParams`] | [`ExtensionsPrepareResponse`] |
//! | [`EXTENSIONS_APPLY`] | [`ExtensionsApplyParams`] | [`ExtensionsListResponse`] |
//! | [`EXTENSIONS_SET_ENABLED`] | [`ExtensionsSetEnabledParams`] | [`ExtensionsListResponse`] |
//! | [`EXTENSIONS_SET_SETTING`] | [`ExtensionsSetSettingParams`] | [`ExtensionsListResponse`] |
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
//! | [`BROWSER_VIEWPORT`] | [`BrowserViewportParams`] | [`BrowserViewportResponse`] |
//! | [`BROWSER_CLOSE`] | [`BrowserCloseParams`] | [`BrowserCloseResponse`] |
//! | [`HOST_INFO`] | [`HostInfoParams`] | [`HostInfo`] |
//! | [`HOST_STREAM_READ`] | [`HostStreamReadParams`] | [`HostStreamReadResponse`] |
//! | [`HOST_UPLOAD_BEGIN`] | [`UploadBeginParams`] | [`UploadBeginResponse`] |
//! | [`HOST_UPLOAD_WRITE`] | [`UploadWriteParams`] | [`UploadWriteResponse`] |
//! | [`HOST_UPLOAD_FINISH`] | [`UploadFinishParams`] | [`UploadFinishResponse`] |
//! | [`HOST_UPLOAD_ABORT`] | [`UploadAbortParams`] | [`UploadAbortResponse`] |
//! | [`HOST_STREAM_CLOSE`] | [`HostStreamCloseParams`] | [`HostStreamCloseResponse`] |
//! | [`HOST_SHELL_OPEN`] | [`HostShellOpenParams`] | [`HostShellOpenResponse`] |
//! | [`HOST_SHELL_INPUT`] | [`HostShellInputParams`] | [`HostShellInputResponse`] |
//! | [`HOST_SHELL_RESIZE`] | [`HostShellResizeParams`] | [`HostShellResizeResponse`] |
//! | [`HOST_SHELL_ATTACH`] | [`HostShellAttachParams`] | [`HostShellAttachResponse`] |
//! | [`HOST_SHELL_END`] | [`HostShellEndParams`] | [`HostShellEndResponse`] |
//! | [`HOST_SHELL_LIST`] | [`HostShellListParams`] | [`HostShellListResponse`] |
//! | [`HOST_SHELL_FOREGROUND`] | [`HostShellForegroundParams`] | [`HostShellForegroundResponse`] |
//!
//! The daemon sends these notifications; clients send none.
//!
//! | Notification | Params |
//! |---|---|
//! | [`SESSION_EVENT`] | [`SessionEventEnvelope`]: [`SessionEventParams`], with the event's time, notification, entry and origin beside it |
//! | [`SESSION_DETACHED`] | [`SessionDetachedParams`] |
//! | [`AUTH_LOGIN_PROMPT`] | [`AuthLoginPromptParams`] |
//! | [`AUTH_LOGIN_FINISHED`] | [`AuthLoginFinishedParams`] |
//! | [`CONFIG_CHANGED`] | [`ConfigChangedParams`] |
//! | [`SHARED_CHANGED`] | [`SharedChangedParams`] |
//! | [`MODEL_CHANGED`] | [`ModelList`] |
//! | [`JOB_CHANGED`] | [`JobChangedParams`] |
//! | [`REMOTE_SESSIONS_CHANGED`] | [`RemoteSessionsChangedParams`] |
//! | [`TRIGGERS_CHANGED`] | [`TriggerList`] |
//! | [`BOT_CHANGED`] | [`BotState`] |
//! | [`DAEMON_STOPPING`] | [`DaemonStoppingParams`] |
//! | [`BROWSER_FRAME`] | [`BrowserFrameParams`] |
//! | [`BROWSER_CURSOR`] | [`BrowserCursorParams`] |
//!
//! [`crate::schema`] publishes every method and notification as JSON Schema.
//! Enums that read values they do not know as `Unknown`, so a protocol minor
//! may add values, have their `Unknown` variant marked `x-rho-other` there,
//! where it matches every value the enum does not list. Absent optional
//! fields are omitted, never sent as `null`, so one schema describes both
//! directions.

use schemars::JsonSchema;
use serde::{de::DeserializeOwned, Serialize};

mod about;
mod agents;
mod auth;
mod background;
pub(crate) mod bot;
pub(crate) mod bot_approval;
pub(crate) mod bot_channel;
pub(crate) mod bot_linked;
pub(crate) mod bot_look;
pub(crate) mod bot_picture;
mod browser;
mod catalog;
mod cliproxyapi;
mod compression;
mod config;
mod config_table;
mod daemon;
mod daemon_feature;
mod daemon_stopping;
mod daemon_update;
mod device;
mod device_join;
mod device_revoke;
mod entries;
mod event;
pub(crate) mod extensions;
pub(crate) mod forge;
mod fs;
mod git;
mod git_head;
mod grant;
mod guest;
mod handoff;
mod hooks_config;
mod hooks_file;
mod hooks_list;
mod hooks_trust;
mod host;
mod input;
mod inspect;
mod instructions_file;
mod job;
mod limits;
mod login;
mod machine_starter;
mod mark;
mod mcp;
mod mcp_answer;
mod mcp_config;
mod mcp_list;
mod mcp_login;
mod mcp_probe;
mod mcp_secret;
mod mcp_status;
mod mcp_tool;
mod mesh;
mod mesh_grant_update;
mod mesh_join;
mod mesh_live;
mod mesh_notices;
mod model_prompts;
mod models;
mod monitor;
mod network_status;
mod options;
mod origin;
mod outcome;
pub(crate) mod place;
mod plugins;
mod process;
mod prompt_templates;
pub(crate) mod provider_setup;
mod providers;
mod pull_request;
mod pull_request_custom;
mod pull_request_detail;
mod queue;
mod runtime;
mod runtime_login;
mod seen;
mod session;
mod session_address;
mod session_cancel;
mod session_commands;
mod session_control;
mod session_evidence;
mod session_hooks;
mod session_new;
mod setup;
mod shared_setup;
mod shell;
mod skills;
mod store;
mod surface;
mod sync;
mod sync_journal;
mod token_usage;
mod tool_output;
pub(crate) mod transcript;
mod tree;
mod trigger;
mod upload;
mod usage;
mod whole;
mod worktree;

pub use about::*;
pub use agents::*;
pub use auth::*;
pub use background::*;
pub use bot::*;
pub use bot_approval::*;
pub use bot_channel::*;
pub use bot_linked::*;
pub use bot_look::*;
pub use bot_picture::*;
pub use browser::*;
pub use catalog::*;
pub use cliproxyapi::*;
pub use compression::*;
pub use config::*;
pub use config_table::*;
pub use daemon::*;
pub use daemon_feature::*;
pub use daemon_stopping::*;
pub use daemon_update::*;
pub use device::*;
pub use device_join::*;
pub use device_revoke::*;
pub use entries::*;
pub use event::*;
pub use extensions::*;
pub use forge::*;
pub use fs::*;
pub use git::*;
pub use git_head::*;
pub use grant::*;
pub use guest::*;
pub use handoff::*;
pub use hooks_config::*;
pub use hooks_file::*;
pub use hooks_list::*;
pub use hooks_trust::*;
pub use host::*;
pub use input::*;
pub use inspect::*;
pub use instructions_file::*;
pub use job::*;
pub use limits::*;
pub use login::*;
pub use machine_starter::*;
pub use mark::*;
pub use mcp::*;
pub use mcp_answer::*;
pub use mcp_config::*;
pub use mcp_list::*;
pub use mcp_login::*;
pub use mcp_probe::*;
pub use mcp_secret::*;
pub use mcp_status::*;
pub use mcp_tool::*;
pub use mesh::*;
pub use mesh_grant_update::*;
pub use mesh_join::*;
pub use mesh_live::*;
pub use mesh_notices::*;
pub use model_prompts::*;
pub use models::*;
pub use monitor::*;
pub use network_status::*;
pub use options::*;
pub use origin::*;
pub use outcome::*;
pub use place::*;
pub use plugins::*;
pub use process::*;
pub use prompt_templates::*;
pub use provider_setup::*;
pub use providers::*;
pub use pull_request::*;
pub use pull_request_custom::*;
pub use pull_request_detail::*;
pub use queue::*;
pub use runtime::*;
pub use runtime_login::*;
pub use seen::*;
pub use session::*;
pub use session_address::*;
pub use session_cancel::*;
pub use session_commands::*;
pub use session_control::*;
pub use session_evidence::*;
pub use session_hooks::*;
pub use session_new::*;
pub use setup::*;
pub use shared_setup::*;
pub use shell::*;
pub use skills::*;
pub use store::*;
pub use surface::*;
pub use sync::*;
pub use sync_journal::*;
pub use token_usage::*;
pub use tool_output::*;
pub use transcript::*;
pub use tree::*;
pub use trigger::*;
pub use upload::*;
pub use usage::*;
pub use whole::*;
pub use worktree::*;

/// A request method with typed params and result.
///
/// Implemented by the zero-sized markers this module and `whole.rs` declare,
/// so [`crate::Client::request`] can check a call's types at compile time. Each
/// pairs `NAME` with the params and result types the daemon uses for that
/// method.
pub trait Method {
    const NAME: &'static str;
    type Params: Serialize + DeserializeOwned + JsonSchema;
    type Result: Serialize + DeserializeOwned + JsonSchema;

    /// A capability the sending connection must advertise before these params
    /// are safe to send. Older daemons can silently ignore unknown fields.
    fn required_feature(_params: &Self::Params) -> Option<DaemonFeature> {
        None
    }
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
            $($method:ident = $method_name:ident: $params:ty $(as $params_wire:ty)? => $result:ty $(as $result_wire:ty)? $([$feature:ident if $p:ident => $condition:expr])?,)+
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
                $(fn required_feature($p: &Self::Params) -> Option<DaemonFeature> {
                    ($condition).then_some(DaemonFeature::$feature)
                })?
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
        // NEXT_MAJOR(rho-protocol): add features, compression, host_info and a required identity to HelloResponse and remove HelloAnswer, HelloAnswered, Client::daemon_features, Client::host_info and Client::daemon_identity.
        // NEXT_MAJOR(rho-protocol): add compression, host_info, hooks_setting, bridge_device and bridge_peer to HelloParams and remove HelloQuery and HelloQueried.
        Hello = HELLO: HelloParams as HelloQuery => HelloResponse as HelloAnswer,
        // NEXT_MAJOR(rho-protocol): add clients, network, service and a required identity to DaemonStatus and remove DaemonStatusAnswer, StatusAnswered and Service::answer_status.
        Status = DAEMON_STATUS: StatusParams => DaemonStatus as DaemonStatusAnswer,
        Stop = DAEMON_STOP: StopParams => StopResponse,
        Restart = DAEMON_RESTART: RestartParams => RestartResponse,
        DaemonUpdateMethod = DAEMON_UPDATE: DaemonUpdateParams => DaemonUpdateResponse,
        DaemonUpdateResultMethod = DAEMON_UPDATE_RESULT: DaemonUpdateResultParams => DaemonUpdateResult,
        DaemonUpdateCheckMethod = DAEMON_UPDATE_CHECK: DaemonUpdateCheckParams => DaemonUpdateCheck,
        Replace = DAEMON_REPLACE: ReplaceParams => ReplaceResponse,
        DevicePair = DEVICE_PAIR: DevicePairParams => DevicePairResponse,
        DeviceList = DEVICE_LIST: DeviceListParams => DeviceListResponse,
        DeviceRevoke = DEVICE_REVOKE: DeviceRevokeParams => DeviceRevokeResponse,
        DevicePushRegister = DEVICE_PUSH_REGISTER: DevicePushRegisterParams => DevicePushRegisterResponse,
        DevicePushUnregister = DEVICE_PUSH_UNREGISTER: DevicePushUnregisterParams => DevicePushUnregisterResponse,
        DevicePushReload = DEVICE_PUSH_RELOAD: DevicePushReloadParams => DevicePushReloadResponse,
        DeviceVouch = DEVICE_VOUCH: DeviceVouchParams => VouchedPairing,
        DeviceRevokeEverywhere = DEVICE_REVOKE_EVERYWHERE: DeviceRevokeEverywhereParams => DeviceRevokeEverywhereResponse,
        DeviceRevokes = DEVICE_REVOKES: DeviceRevokesParams => DeviceRevokesResponse,
        DeviceRevokesDismiss = DEVICE_REVOKES_DISMISS: DeviceRevokesDismissParams => DeviceRevokesDismissResponse,
        MeshLinkCode = MESH_LINK_CODE: MeshLinkCodeParams => MeshLinkCodeResponse,
        MeshLink = MESH_LINK: MeshLinkParams => MeshLinkResponse,
        MeshList = MESH_LIST: MeshListParams => MeshListResponse,
        MeshUnlink = MESH_UNLINK: MeshUnlinkParams => MeshUnlinkResponse,
        MeshGrantGet = MESH_GRANT_GET: MeshGrantGetParams => MeshGrantResponse,
        MeshGrantSet = MESH_GRANT_SET: MeshGrantSetParams => MeshGrantResponse,
        MeshGrantUpdate = MESH_GRANT_UPDATE: MeshGrantUpdateParams => MeshGrantResponse,
        MeshListen = MESH_LISTEN: MeshListenParams => MeshListenResponse,
        MeshRename = MESH_RENAME: MeshRenameParams => MeshRenameResponse,
        MeshPing = MESH_PING: MeshPingParams => MeshPingResponse,
        MeshUnlinked = MESH_UNLINKED: MeshUnlinkedParams => MeshUnlinkedResponse,
        MeshGrantReport = MESH_GRANT_REPORT: MeshGrantReportParams => MeshGrantReportResponse,
        MeshAway = MESH_AWAY: MeshAwayParams => MeshAwayResponse,
        MeshNotices = MESH_NOTICES: MeshNoticesParams => MeshNoticesResponse,
        MeshDeviceMint = MESH_DEVICE_MINT: MeshDeviceMintParams => VouchedPairing,
        MeshAcceptVouched = MESH_ACCEPT_VOUCHED: MeshAcceptVouchedParams => MeshAcceptVouchedResponse,
        MeshLinkAll = MESH_LINK_ALL: MeshLinkAllParams => MeshLinkAllResponse,
        MeshVouchLink = MESH_VOUCH_LINK: MeshVouchLinkParams => MeshVouchLinkResponse,
        MeshLinkMint = MESH_LINK_MINT: MeshLinkMintParams => MeshLinkCodeResponse,
        MeshRemoveEverywhere = MESH_REMOVE_EVERYWHERE: MeshRemoveEverywhereParams => MeshRemoveEverywhereResponse,
        MeshUnlinkPeer = MESH_UNLINK_PEER: MeshUnlinkPeerParams => MeshUnlinkedResponse,
        MeshDeviceRevoke = MESH_DEVICE_REVOKE: MeshDeviceRevokeParams => MeshDeviceRevokeResponse,
        MeshSharedExchange = MESH_SHARED_EXCHANGE: SharedExchange => SharedExchange,
        // NEXT_MAJOR(rho-protocol): add runtime, runtime_options, permission_mode and unattended to SessionNewParams and remove SessionNewQuery, SessionNewQueried and Service::new_session_query.
        SessionNew = SESSION_NEW: SessionNewParams as SessionNewQuery => SessionNewResponse,
        SessionFork = SESSION_FORK: SessionForkParams => SessionForkResponse,
        // NEXT_MAJOR(rho-protocol): add message and sent_again to SessionPromptResponse and remove SessionPromptAnswer, SessionPromptAnswered and Service::answer_prompt.
        // NEXT_MAJOR(rho-protocol): fold SessionPromptQuery::from into PromptAuthor as Session { id }, add unattended to SessionPromptParams and remove SessionPromptQuery, SessionPromptQueried and Service::answer_prompt_query.
        SessionPrompt = SESSION_PROMPT: SessionPromptParams as SessionPromptQuery => SessionPromptResponse as SessionPromptAnswer,
        SessionPromptSent = SESSION_PROMPT_SENT: SessionPromptSentParams => SessionPromptSentResponse,
        SessionQueueRead = SESSION_QUEUE_READ: SessionQueueMessageParams => SessionQueueReadResponse,
        SessionQueueRemove = SESSION_QUEUE_REMOVE: SessionQueueMessageParams => SessionQueueRemoveResponse,
        SessionQueueSendNow = SESSION_QUEUE_SEND_NOW: SessionQueueMessageParams => SessionQueueSendNowResponse,
        // NEXT_MAJOR(rho-protocol): add turn to SessionCancelParams and remove SessionCancelQuery, SessionCancelQueried and QueueService::stop_turn.
        SessionCancel = SESSION_CANCEL: SessionCancelParams as SessionCancelQuery => SessionCancelResponse,
        // NEXT_MAJOR(rho-protocol): replace SessionSteerParams::text with content: Vec<ContentBlock>, as a prompt carries, add from, idempotency_key, expected_turn and max_permission_mode to SessionSteerParams, and remove SessionSteerQuery, SessionSteerQueried and Service::steer_session_query.
        SessionSteer = SESSION_STEER: SessionSteerParams as SessionSteerQuery => SessionSteerResponse,
        SessionUnsteer = SESSION_UNSTEER: SessionUnsteerParams => SessionUnsteerResponse,
        // NEXT_MAJOR(rho-protocol): add fingerprint to SessionAnswerParams and remove SessionAnswerQuery, SessionAnswerQueried and Service::answer_session_query.
        SessionAnswer = SESSION_ANSWER: SessionAnswerParams as SessionAnswerQuery => SessionAnswerResponse,
        SessionAnswerQuestion = SESSION_ANSWER_QUESTION: SessionAnswerQuestionParams => SessionAnswerQuestionResponse,
        SessionAnswerQuestionByAgent = SESSION_ANSWER_QUESTION_BY_AGENT: SessionAnswerQuestionByAgentParams => SessionAnswerQuestionByAgentResponse,
        SessionControlAct = SESSION_CONTROL_ACT: SessionControlActParams => SessionControlActResponse,
        SessionHold = SESSION_HOLD: SessionHoldParams => SessionHoldResponse,
        SessionSurfaceAction = SESSION_SURFACE_ACTION: SessionSurfaceActionParams => SessionSurfaceActionResponse,
        // NEXT_MAJOR(rho-protocol): add after_entry, window, known_surfaces and defer_tool_output to SessionAttachParams and SessionObserveParams, unattended to SessionAttachParams, and resumed_after, earlier and missing to SessionAttachResponse, and remove SessionAttachQuery, SessionObserveQuery, SessionAttachAnswer, SessionAttachQueried, SessionObserveQueried, Service::attach_session_query and Service::observe_session_query.
        SessionAttach = SESSION_ATTACH: SessionAttachParams as SessionAttachQuery => SessionAttachResponse as SessionAttachAnswer,
        // NEXT_MAJOR(rho-protocol): add after_entry, window, known_surfaces and defer_tool_output to SessionAttachParams and SessionObserveParams, unattended to SessionAttachParams, and resumed_after, earlier and missing to SessionAttachResponse, and remove SessionAttachQuery, SessionObserveQuery, SessionAttachAnswer, SessionAttachQueried, SessionObserveQueried, Service::attach_session_query and Service::observe_session_query.
        SessionObserve = SESSION_OBSERVE: SessionObserveParams as SessionObserveQuery => SessionAttachResponse as SessionAttachAnswer,
        SessionExportBegin = SESSION_EXPORT_BEGIN: SessionExportBeginParams => SessionExportBeginResponse,
        SessionExportRead = SESSION_EXPORT_READ: SessionExportReadParams => SessionExportReadResponse,
        SessionExportClose = SESSION_EXPORT_CLOSE: SessionExportCloseParams => SessionExportCloseResponse,
        SessionHistory = SESSION_HISTORY: SessionHistoryParams => SessionHistoryResponse,
        SessionToolOutput = SESSION_TOOL_OUTPUT: SessionToolOutputParams => SessionToolOutputResponse,
        SessionDetach = SESSION_DETACH: SessionDetachParams => SessionDetachResponse,
        SessionConfigure = SESSION_CONFIGURE: SessionConfigureParams => SessionConfigureResponse,
        SessionStartedInherit = SESSION_STARTED_INHERIT: SessionStartedInheritParams => SessionStartedInheritResponse,
        // NEXT_MAJOR(rho-protocol): add missing_secrets and tools to SessionMcpServer and remove SessionMcpInventoryAnswer, SessionMcpServerAnswer, SessionMcpReloadAnswer, SessionMcpAnswered, SessionMcpReloadAnswered, Service::answer_session_mcp and Service::answer_session_mcp_reload.
        SessionMcp = SESSION_MCP: SessionMcpParams => SessionMcpInventory as SessionMcpInventoryAnswer,
        SessionMcpCatalogRead = SESSION_MCP_CATALOG: SessionMcpCatalogParams => SessionMcpCatalog,
        SessionMcpResourceRead = SESSION_MCP_RESOURCE: SessionMcpResourceParams => SessionMcpResourceResponse,
        SessionMcpComplete = SESSION_MCP_COMPLETE: SessionMcpCompleteParams => SessionMcpCompleteResponse,
        SessionMcpReload = SESSION_MCP_RELOAD: SessionMcpReloadParams => SessionMcpReloadResponse as SessionMcpReloadAnswer,
        // NEXT_MAJOR(rho-protocol): move title and preview onto SessionProcess and remove SessionProcessesAnswered.
        SessionProcesses = SESSION_PROCESSES: SessionProcessesParams => SessionProcessesResponse as SessionProcessesAnswer,
        // NEXT_MAJOR(rho-protocol): add awaited and process_title to BackgroundWork and remove SessionBackgroundListAnswer, ListedSessionBackground, ListedBackgroundWork, SessionBackgroundListAnswered and Service::answer_session_background_list.
        SessionBackgroundList = SESSION_BACKGROUND_LIST: SessionBackgroundListParams => SessionBackgroundListResponse as SessionBackgroundListAnswer,
        SessionBackgroundStop = SESSION_BACKGROUND_STOP: SessionBackgroundStopParams => SessionBackgroundStopResponse,
        SessionBackgroundHold = SESSION_BACKGROUND_HOLD: SessionBackgroundHoldParams => SessionBackgroundHoldResponse,
        SessionBackgroundEnded = SESSION_BACKGROUND_ENDED: SessionBackgroundEndedParams => SessionBackgroundEndedResponse,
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
        SessionCommandsRefresh = SESSION_COMMANDS_REFRESH: SessionCommandsRefreshParams => SessionCommandsRefreshResponse,
        SessionList = SESSION_LIST: SessionListParams => SessionListResponse,
        SessionListDetailed = SESSION_LIST_DETAILED: SessionListParams => SessionListDetailedResponse,
        SessionOwned = SESSION_OWNED: SessionOwnedParams => SessionOwnedResponse,
        SessionSearch = SESSION_SEARCH: SessionSearchParams => SessionSearchResponse,
        SessionEvidenceRead = SESSION_EVIDENCE: SessionEvidenceParams => SessionEvidenceResponse,
        SessionRename = SESSION_RENAME: SessionRenameParams => SessionRenameResponse,
        SessionMarkMethod = SESSION_MARK: SessionMarkParams => SessionMarkResponse,
        SessionPlace = SESSION_PLACE: SessionPlaceParams => SessionPlaceResponse,
        SessionSeenMethod = SESSION_SEEN: SessionSeenParams => SessionSeenResponse,
        SessionDelete = SESSION_DELETE: SessionDeleteParams => SessionDeleteResponse,
        // NEXT_MAJOR(rho-protocol): add follow, finished, counts_turn_time and sessions to JobListParams and remove JobListQuery and JobListQueried.
        JobList = JOB_LIST: JobListParams as JobListQuery => JobListResponse,
        WorktreePrune = WORKTREE_PRUNE: WorktreePruneParams => WorktreePruneResponse,
        WorktreeList = WORKTREE_LIST: WorktreeListParams => WorktreeListResponse,
        WorktreeDelete = WORKTREE_DELETE: WorktreeDeleteParams => WorktreeDeleteResponse,
        TriggersList = TRIGGERS_LIST: TriggersListParams => TriggerList,
        TriggersSave = TRIGGERS_SAVE: TriggersSaveParams => TriggersSaveResponse,
        TriggersRemove = TRIGGERS_REMOVE: TriggersRemoveParams => TriggersRemoveResponse,
        TriggersPause = TRIGGERS_PAUSE: TriggersPauseParams => TriggersPauseResponse,
        TriggersRun = TRIGGERS_RUN: TriggersRunParams => TriggerRunAnswer,
        BotGet = BOT_GET: BotGetParams => BotState,
        BotAdd = BOT_ADD: BotAddParams => BotState
            [MultipleBots if p => p.additional],
        BotSet = BOT_SET: BotSetParams => BotSetResponse
            [MultipleBots if p => p.bot_id.is_some()],
        BotOpen = BOT_OPEN: BotOpenParams => BotOpenResponse
            [MultipleBots if p => p.bot_id.is_some()],
        BotDiscordAdd = BOT_DISCORD_ADD: BotDiscordAddParams => BotState
            [MultipleBots if p => p.bot_id.is_some() || p.create_only],
        BotRemovalRead = BOT_REMOVAL: BotRemovalParams => BotRemoval
            [MultipleBots if p => p.bot_id.is_some()],
        BotDiscordRemove = BOT_DISCORD_REMOVE: BotDiscordRemoveParams => BotChangeResponse
            [MultipleBots if p => p.bot_id.is_some()],
        BotRemove = BOT_REMOVE: BotRemoveParams => BotChangeResponse
            [MultipleBots if p => p.bot_id.is_some()],
        BotChannels = BOT_CHANNELS: BotChannelsParams => BotChannelsResponse
            [MultipleBots if p => p.bot_id.is_some()],
        BotChannelAdd = BOT_CHANNEL_ADD: BotChannelParams => BotChangeResponse
            [MultipleBots if p => p.bot_id.is_some()],
        BotChannelOpen = BOT_CHANNEL_OPEN: BotChannelParams => BotChannelOpenResponse
            [MultipleBots if p => p.bot_id.is_some()],
        BotChannelRemove = BOT_CHANNEL_REMOVE: BotChannelParams => BotChangeResponse
            [MultipleBots if p => p.bot_id.is_some()],
        BotChannelWriters = BOT_CHANNEL_WRITERS: BotChannelParams => BotChannelWritersResponse
            [MultipleBots if p => p.bot_id.is_some()],
        BotChannelLead = BOT_CHANNEL_LEAD: BotChannelLeadParams => BotChannelLeadResponse
            [MultipleBots if _params => true],
        BotChannelSetWorkApproval = BOT_CHANNEL_WORK_APPROVAL: BotChannelWorkApprovalParams => BotChangeResponse
            [MultipleBots if _params => true],
        BotChannelSetPostApproval = BOT_CHANNEL_POST_APPROVAL: BotChannelWorkApprovalParams => BotChangeResponse
            [MultipleBots if _params => true],
        BotChannelSetDefaultMode = BOT_CHANNEL_DEFAULT_MODE: BotChannelDefaultModeParams => BotChangeResponse
            [MultipleBots if _params => true],
        BotChannelSetShellAccess = BOT_CHANNEL_SHELL_ACCESS: BotChannelShellAccessParams => BotChannelShellAccessResponse
            [MultipleBots if _params => true],
        BotChannelSetWebAccess = BOT_CHANNEL_WEB_ACCESS: BotChannelWebAccessParams => BotChangeResponse
            [MultipleBots if _params => true],
        BotChannelSetLevel = BOT_CHANNEL_LEVEL: BotChannelLevelParams => BotChangeResponse
            [MultipleBots if p => p.bot_id.is_some()],
        BotChannelCanRead = BOT_CHANNEL_CAN_READ: BotChannelCanReadParams => BotChangeResponse
            [MultipleBots if p => p.bot_id.is_some()],
        BotLinkedFolderAsked = BOT_LINKED_FOLDER: BotLinkedFolderParams => BotLinkedFolderResponse,
        BotLinkedRead = BOT_LINKED_READ: BotLinkedReadParams => BotLinkedReadResponse,
        RuntimeList = RUNTIME_LIST: RuntimeListParams => RuntimeListResponse,
        RuntimeInstallMethod = RUNTIME_INSTALL: RuntimeInstallParams => RuntimeInstallResponse,
        RuntimeLogout = RUNTIME_LOGOUT: RuntimeLogoutParams => RuntimeLogoutResponse,
        RuntimeSignInStatus = RUNTIME_SIGN_IN_STATUS: RuntimeSignInStatusParams => RuntimeSignInStatusResponse,
        RuntimeLogin = RUNTIME_LOGIN: RuntimeLoginParams => RuntimeLoginResponse,
        RuntimeLoginCode = RUNTIME_LOGIN_CODE: RuntimeLoginCodeParams => RuntimeLoginCodeResponse,
        MonitorGet = LIMITS_CLIPROXYAPI_GET: MonitorGetParams => MonitorGetResponse,
        MonitorValidate = LIMITS_CLIPROXYAPI_VALIDATE: MonitorValidateParams => MonitorValidateResponse,
        MonitorEnable = LIMITS_CLIPROXYAPI_ENABLE: MonitorEnableParams => MonitorEnableResponse,
        LimitsRead = LIMITS_READ: LimitsReadParams => LimitsReadResponse,
        UsageHistoryRead = USAGE_HISTORY_READ: UsageHistoryReadParams => UsageHistoryReadResponse,
        ProviderList = PROVIDER_LIST: ProviderListParams => ProviderListResponse,
        ProviderSetup = PROVIDER_SETUP: ProviderSetupParams => ProviderSetupResponse,
        AuthList = AUTH_LIST: AuthListParams => AuthListResponse,
        CliProxyApiGet = AUTH_CLIPROXYAPI_GET: CliProxyApiGetParams => CliProxyApiGetResponse,
        CliProxyApiSet = AUTH_CLIPROXYAPI_SET: CliProxyApiSetParams => CliProxyApiSetResponse,
        AuthKey = AUTH_KEY: AuthKeyParams => AuthKeyResponse,
        AuthLogout = AUTH_LOGOUT: AuthLogoutParams => AuthLogoutResponse,
        AuthLogin = AUTH_LOGIN: AuthLoginParams => AuthLoginResponse,
        AuthLoginCancel = AUTH_LOGIN_CANCEL: AuthLoginCancelParams => AuthLoginCancelResponse,
        AuthChooseStore = AUTH_CHOOSE_STORE: AuthChooseStoreParams => AuthChooseStoreResponse,
        // NEXT_MAJOR(rho-protocol): add unlimited: bool to SettingKind::Integer and automatic: bool to SettingSpec, and remove ConfigSchemaAnswer, ConfigSchemaAnswered and SettingsService::answer_config_schema.
        ConfigSchemaMethod = CONFIG_SCHEMA: ConfigSchemaParams => ConfigSchema as ConfigSchemaAnswer,
        ConfigRegister = CONFIG_REGISTER: ConfigRegisterParams => ConfigRegisterResponse,
        ConfigGet = CONFIG_GET: ConfigGetParams => ConfigGetResponse,
        ConfigSet = CONFIG_SET: ConfigSetParams => ConfigSetResponse,
        ConfigTableGet = CONFIG_TABLE_GET: ConfigTableGetParams => ConfigTableGetResponse,
        ConfigTableSet = CONFIG_TABLE_SET: ConfigTableSetParams => ConfigTableSetResponse,
        SharedGet = SHARED_GET: SharedGetParams => SharedSetup,
        SharedStart = SHARED_START: SharedStartParams => SharedSetup,
        SharedStop = SHARED_STOP: SharedStopParams => SharedStopResponse,
        // NEXT_MAJOR(rho-protocol): fold SharedSetQuery::replaces into SharedSetParams::Edit and remove SharedSetQuery, SharedSetQueried and SettingsService::shared_set_query.
        SharedSet = SHARED_SET: SharedSetParams as SharedSetQuery => SharedItem,
        SharedFollow = SHARED_FOLLOW: SharedFollowParams => SharedItem,
        SharedOnlyHere = SHARED_ONLY_HERE: SharedOnlyHereParams => SharedItem,
        ModelListMethod = MODEL_LIST: ModelListParams => ModelList,
        ModelRefresh = MODEL_REFRESH: ModelRefreshParams => ModelRefreshResponse,
        McpList = MCP_LIST: McpListParams => McpListResponse,
        GuestCreate = GUEST_CREATE: GuestCreateParams => GuestCreateResponse,
        GuestStatus = GUEST_STATUS: GuestStatusParams => GuestStatusResponse,
        GuestInstall = GUEST_INSTALL: GuestInstallParams => GuestInstallResponse,
        GuestRevoke = GUEST_REVOKE: GuestRevokeParams => GuestRevokeResponse,
        McpGet = MCP_GET: McpGetParams => McpGetResponse,
        McpConfigGet = MCP_CONFIG_GET: McpConfigGetParams => McpConfigGetResponse,
        McpConfigSet = MCP_CONFIG_SET: McpConfigSetParams => McpConfigSetResponse,
        McpSecretSet = MCP_SECRET_SET: McpSecretSetParams => McpSecretSetResponse,
        McpSecretStatus = MCP_SECRET_STATUS: McpSecretStatusParams => McpSecretStatusResponse,
        McpProbe = MCP_PROBE: McpProbeParams => McpProbeResponse,
        McpLogin = MCP_LOGIN: McpLoginParams => McpLoginResponse,
        McpLoginComplete = MCP_LOGIN_COMPLETE: McpLoginCompleteParams => McpLoginCompleteResponse,
        McpSecretDelete = MCP_SECRET_DELETE: McpSecretDeleteParams => McpSecretDeleteResponse,
        HooksList = HOOKS_LIST: HooksListParams => HooksListResponse,
        HooksFileGet = HOOKS_FILE_GET: HooksFileGetParams => HooksFileGetResponse,
        HooksFileSet = HOOKS_FILE_SET: HooksFileSetParams => HooksFileSetResponse,
        HooksConfigGet = HOOKS_CONFIG_GET: HooksConfigGetParams => HooksConfigGetResponse,
        HooksConfigSet = HOOKS_CONFIG_SET: HooksConfigSetParams => HooksConfigSetResponse,
        HooksTrustSet = HOOKS_TRUST_SET: HooksTrustSetParams => HooksTrustSetResponse,
        InstructionsFileGet = INSTRUCTIONS_FILE_GET: InstructionsFileGetParams => InstructionsFileGetResponse,
        InstructionsFileSet = INSTRUCTIONS_FILE_SET: InstructionsFileSetParams => InstructionsFileSetResponse,
        ModelPromptsList = MODEL_PROMPTS_LIST: ModelPromptsListParams => ModelPromptsListResponse,
        ModelPromptsFileSet = MODEL_PROMPTS_FILE_SET: ModelPromptsFileSetParams => ModelPromptsFileSetResponse,
        ModelPromptsFileDelete = MODEL_PROMPTS_FILE_DELETE: ModelPromptsFileDeleteParams => ModelPromptsFileDeleteResponse,
        PromptTemplatesList = PROMPT_TEMPLATES_LIST: PromptTemplatesListParams => PromptTemplatesListResponse,
        PromptTemplatesFileSet = PROMPT_TEMPLATES_FILE_SET: PromptTemplatesFileSetParams => PromptTemplatesFileSetResponse,
        PromptTemplatesFileDelete = PROMPT_TEMPLATES_FILE_DELETE: PromptTemplatesFileDeleteParams => PromptTemplatesFileDeleteResponse,
        SkillsList = SKILLS_LIST: SkillsListParams => SkillsListResponse,
        SkillsFileGet = SKILLS_FILE_GET: SkillsFileGetParams => SkillsFileGetResponse,
        SkillsFileSet = SKILLS_FILE_SET: SkillsFileSetParams => SkillsFileSetResponse,
        SkillsDelete = SKILLS_DELETE: SkillsDeleteParams => SkillsDeleteResponse,
        AgentsList = AGENTS_LIST: AgentsListParams => AgentsListResponse,
        AgentsModelSet = AGENTS_MODEL_SET: AgentsModelSetParams => AgentsModelSetResponse,
        AgentsFileGet = AGENTS_FILE_GET: AgentsFileGetParams => AgentsFileGetResponse,
        AgentsFileSet = AGENTS_FILE_SET: AgentsFileSetParams => AgentsFileSetResponse,
        AgentsFileDelete = AGENTS_FILE_DELETE: AgentsFileDeleteParams => AgentsFileDeleteResponse,
        ExtensionsList = EXTENSIONS_LIST: ExtensionsListParams => ExtensionsListResponse,
        ExtensionsPrepare = EXTENSIONS_PREPARE: ExtensionsPrepareParams => ExtensionsPrepareResponse,
        ExtensionsApply = EXTENSIONS_APPLY: ExtensionsApplyParams => ExtensionsListResponse,
        ExtensionsSetEnabled = EXTENSIONS_SET_ENABLED: ExtensionsSetEnabledParams => ExtensionsListResponse,
        ExtensionsSetSetting = EXTENSIONS_SET_SETTING: ExtensionsSetSettingParams => ExtensionsListResponse,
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
        BrowserViewportMethod = BROWSER_VIEWPORT: BrowserViewportParams => BrowserViewportResponse,
        BrowserClose = BROWSER_CLOSE: BrowserCloseParams => BrowserCloseResponse,
        HostInfoMethod = HOST_INFO: HostInfoParams => HostInfo,
        HostStreamRead = HOST_STREAM_READ: HostStreamReadParams => HostStreamReadResponse,
        UploadBegin = HOST_UPLOAD_BEGIN: UploadBeginParams as NamedUploadBeginParams => UploadBeginResponse,
        UploadWrite = HOST_UPLOAD_WRITE: UploadWriteParams => UploadWriteResponse,
        UploadFinish = HOST_UPLOAD_FINISH: UploadFinishParams => UploadFinishResponse,
        UploadAbort = HOST_UPLOAD_ABORT: UploadAbortParams => UploadAbortResponse,
        HostStreamClose = HOST_STREAM_CLOSE: HostStreamCloseParams => HostStreamCloseResponse,
        FsLook = FS_LOOK: FsLookParams => FsLookResponse,
        FsFiles = FS_FILES: FsFilesParams => FsFilesResponse,
        FsReadMethod = FS_READ: FsReadParams => FsRead,
        FsWriteMethod = FS_WRITE: FsWriteParams => FsWrite,
        FsIsFile = FS_IS_FILE: FsIsFileParams => FsIsFileResponse,
        FsMakeFolder = FS_MAKE_FOLDER: FsMakeFolderParams => FsMakeFolderResponse,
        FsRemoveEmptyFolder = FS_REMOVE_EMPTY_FOLDER: FsRemoveEmptyFolderParams => FsRemoveEmptyFolderResponse,
        GitRepos = GIT_REPOS: GitReposParams => GitReposResponse,
        GitDiffMethod = GIT_DIFF: GitDiffParams => GitDiff,
        GitClone = GIT_CLONE: GitCloneParams => GitCloneResponse,
        ForgeList = FORGE_LIST: ForgeListParams => ForgeListResponse,
        ForgeAct = FORGE_ACT: ForgeActParams => ForgeActResponse,
        ForgeDiffMethod = FORGE_DIFF: ForgeDiffParams => ForgeDiff,
        ForgeArtifacts = FORGE_ARTIFACTS: ForgeArtifactsParams => ForgeArtifactsResponse,
        ForgeShow = FORGE_SHOW: ForgeShowParams => PullRequestDetail,
        ForgeStatus = FORGE_STATUS: ForgeStatusParams => GhStatus,
        ForgePullRequestAct = FORGE_PULL_REQUEST_ACT: ForgePullRequestActParams => ForgePullRequestActResponse,
        ForgeFetch = FORGE_FETCH: ForgeFetchParams => ForgeFetchResponse,
        HostShellOpen = HOST_SHELL_OPEN: HostShellOpenParams => HostShellOpenResponse,
        HostShellInput = HOST_SHELL_INPUT: HostShellInputParams => HostShellInputResponse,
        HostShellResize = HOST_SHELL_RESIZE: HostShellResizeParams => HostShellResizeResponse,
        HostShellAttach = HOST_SHELL_ATTACH: HostShellAttachParams => HostShellAttachResponse,
        HostShellEnd = HOST_SHELL_END: HostShellEndParams => HostShellEndResponse,
        HostShellList = HOST_SHELL_LIST: HostShellListParams => HostShellListResponse,
        HostShellForeground = HOST_SHELL_FOREGROUND: HostShellForegroundParams => HostShellForegroundResponse,
    }
    notifications {
        // NEXT_MAJOR(rho-protocol): add optional at, notification and after_entry fields to SessionEventParams and remove SessionEventEnvelope.
        SessionEventNotification = SESSION_EVENT: SessionEventParams as SessionEventEnvelope,
        SessionDetachedNotification = SESSION_DETACHED: SessionDetachedParams,
        AuthLoginPromptNotification = AUTH_LOGIN_PROMPT: AuthLoginPromptParams,
        AuthLoginFinishedNotification = AUTH_LOGIN_FINISHED: AuthLoginFinishedParams,
        ConfigChangedNotification = CONFIG_CHANGED: ConfigChangedParams,
        SharedChangedNotification = SHARED_CHANGED: SharedChangedParams,
        ModelChangedNotification = MODEL_CHANGED: ModelList,
        JobChangedNotification = JOB_CHANGED: JobChangedParams,
        RemoteSessionsChangedNotification = REMOTE_SESSIONS_CHANGED: RemoteSessionsChangedParams,
        TriggersChangedNotification = TRIGGERS_CHANGED: TriggerList,
        BotChangedNotification = BOT_CHANGED: BotState,
        DaemonStoppingNotification = DAEMON_STOPPING: DaemonStoppingParams,
        BrowserFrameNotification = BROWSER_FRAME: BrowserFrameParams,
        BrowserCursorNotification = BROWSER_CURSOR: BrowserCursorParams,
    }
}

/// Whether a count is zero, for `skip_serializing_if` on a count that
/// defaults to it.
fn is_zero(count: &u32) -> bool {
    *count == 0
}
