---
title: Renamed in the Rust crates
---

Symbol renames and removals for `rho-protocol` 2.0 and `rho-providers` 5.0. See [Rust crates and protocol](/moving-to-4/crates) for context.

## rho-protocol

### Types

| Old | New |
| --- | --- |
| `SessionNewQuery` | `SessionNewParams` |
| `SessionAttachQuery` | `SessionAttachParams` |
| `SessionObserveQuery` | `SessionObserveParams` |
| `SessionCancelQuery` | `SessionCancelParams` |
| `SessionAnswerQuery` | `SessionAnswerParams` |
| `JobListQuery` | `JobListParams` |
| `HelloQuery` | `HelloParams` |
| `BotChannelWorkApprovalParams` | `BotChannelApprovalParams` |
| `SessionAttachAnswer` | `SessionAttachResponse` |
| `SessionPromptAnswer` | `SessionPromptResponse` |
| `HelloAnswer` | `HelloResponse` |
| `DaemonStatusAnswer` | `DaemonStatus` |
| `SessionEventEnvelope` | `SessionEventParams` |
| `SessionBackgroundListAnswer`, `ListedSessionBackground` | `JobLive::background` |
| `ListedBackgroundWork` | `BackgroundWork` |
| `SessionProcessesAnswer` | `SessionProcessesResponse` |
| `ListedProcess` | `SessionProcess` |
| `ListedProcessOutput` | `ProcessOutput` |
| `SessionMcpInventoryAnswer` | `SessionMcpInventory` |
| `SessionMcpServerAnswer` | `SessionMcpServer` |
| `SessionMcpReloadAnswer` | `SessionMcpReloadResponse` |
| `VersionRefusal` | `VersionMismatch` |
| `Pairing`, for a token alone | `TokenPairing` |
| `AnyPairing` | `Pairing` |
| `BotWorkApproval` | `BotApprovalSetting` |
| `BrowserFrameSender`, `BrowserFrames` | `BrowserRelaySender`, `BrowserRelay` |
| `HandshakeOptions` | `ClientHello::compressed`, `with_host_info` and `with_hooks_setting` |
| `HOST_STREAM_FAILURE_MAX_BYTES` | `HOST_STREAM_END_WORDS_MAX_BYTES` |
| `SessionNewQueried`, `SessionAttachQueried`, `SessionObserveQueried`, `SessionCancelQueried`, `SessionAnswerQueried`, `JobListQueried`, `HelloQueried` | Same name without `Queried` |
| `SessionPromptAnswered`, `SessionProcessesAnswered`, `SessionMcpAnswered`, `SessionMcpReloadAnswered`, `HelloAnswered`, `StatusAnswered` | Same name without `Answered` |
| `DaemonNotification::SessionEventEnvelope` | `DaemonNotification::SessionEvent` |
| `EndedBackgroundWork::process_title` | `EndedBackgroundWork::work.process_title` |
| `SessionChange::SelectNode` with a string | `SessionChange::SelectNode` with a `TreeNodeId` |
| `ProviderEntry::methods`, `SignInMethod` | `ProviderEntry::setup`, `ProviderOffer` |
| `AuthKind::Keyless` | Removed |
| `CliProxyApi…` types, `AUTH_CLIPROXYAPI_GET` and `AUTH_CLIPROXYAPI_SET` | `ProviderSetup` |
| `DetailedSessionSummary`, `SessionListDetailed`, `SessionListDetailedResponse` | `SessionSummary`, `SessionList`, `SessionListResponse` |
| `HolderRemoteSession` | `RemoteSessionSummary` |
| `ChildInfo`, `JobSummary::child` | `JobSummary::role`, `agent`, `engine` and `title` |
| `parent`, `parent_address` and `started_by_machine` of `JobSummary` and `DetailedSessionSummary` | `started_by`, a `Starter` |
| `SessionInspect`, `SessionInspectParams`, `SessionInspectResponse`, `SessionProviderContextReport` | `SessionReportMethod`, `SessionReportParams`, `SessionReportResponse`, `SessionReportData` |
| `ChildThreads`, `SessionSetup::child_threads` | Removed |

### Methods

| Old | New |
| --- | --- |
| `Notifications::with_session_event_envelopes` | Removed. Every session event has its time and card. |
| `Service::new_session_query` | `new_session` |
| `Service::attach_session_query` | `attach_session` |
| `Service::observe_session_query` | `observe_session` |
| `Service::answer_session_query` | `answer_session` |
| `QueueService::stop_turn` | `Service::cancel_session` |
| `Service::answer_prompt` | `prompt_session` |
| `Service::answer_session_processes` | `session_processes` |
| `Service::answer_session_mcp` | `session_mcp` |
| `Service::answer_session_mcp_reload` | `session_mcp_reload` |
| `Service::answer_status` | `status` |
| `Service::left_connection` | `left` |
| `Service::control_browser_from` | `control_browser` |
| `SettingsService::read_device_limits_query` | `read_device_limits` |
| `Client::handshake_with_options`, `handshake_with_io_options` | `Client::handshake`, with the options on its `ClientHello` |
| `LocalDaemon::with_handshake_options` | The same methods of `ClientHello` |
| `Client::host_info` | `HelloResponse::host_info` |
| `RefusedClient::update_check_with` | `update_check` |
| `subscription_of`, `Publisher::try_publish_event` | `subscription`, `Publisher::try_publish` |
| `browser_frames` | `browser_relay` |
| `JobWatch::built` | `JobWatch::new` |
| `ProviderListParams::new()` | `ProviderListParams::new(environment)` |
| `SettingsService::get_cliproxyapi`, `set_cliproxyapi` | `setup_provider` |

## rho-providers

| Old | New |
| --- | --- |
| `start_kimi_device_login`, `complete_kimi_device_login` | `ProviderAuthentication::start_interactive_login` with `kimi-oauth` |
| `start_openrouter_browser_login`, `complete_openrouter_browser_login` | `ProviderAuthentication::start_interactive_login` with `openrouter-oauth` |
| `save_openrouter_oauth_key` | `CompletedAuthentication::save` |
| `KimiDeviceLogin`, `OpenRouterBrowserLogin` | `InteractiveLogin` |
| `KimiOAuthError` | `AccountError` |
| `OpenRouterOAuthError` | `AuthenticationError` |
| `KimiAuthManager` | `AccountAuthManager` |
| `KimiTokens` | `AccountTokens` |
| `load_kimi_tokens`, `save_kimi_tokens`, `save_refreshed_kimi_tokens`, `refresh_kimi_tokens`, `KIMI_TOKENS_ACCOUNT` | Removed. Rho reads, saves and renews the tokens itself. |
| `ProviderAuthKind::KimiOAuth` | `ProviderAuthKind::Account` |
| `ProviderAuthKind::BearerCredential` | `ProviderAuthKind::BrowserKey` |
| `BrowserOAuthFlow`, `BearerCredentialAcquisition` | `BrowserKeyLogin` |
| `SystemOneLimits::TYPESAFE` | `ProviderDescriptor::system_one_limits` |
| `ProviderDescriptor::effective_context_fallback` | Removed |
| `generic_login_method_prompt` | Removed |
