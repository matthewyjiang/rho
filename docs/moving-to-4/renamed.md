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
| `SessionAttachAnswer` | `SessionAttachResponse` |
| `SessionPromptAnswer` | `SessionPromptResponse` |
| `SessionEventEnvelope` | `SessionEventParams` |
| `SessionBackgroundListAnswer` | `SessionBackgroundListResponse` |
| `ListedSessionBackground` | `SessionBackground` |
| `ListedBackgroundWork` | `BackgroundWork` |
| `SessionProcessesAnswer` | `SessionProcessesResponse` |
| `ListedProcess` | `SessionProcess` |
| `ListedProcessOutput` | `ProcessOutput` |
| `SessionMcpInventoryAnswer` | `SessionMcpInventory` |
| `SessionMcpServerAnswer` | `SessionMcpServer` |
| `SessionMcpReloadAnswer` | `SessionMcpReloadResponse` |
| `SessionNewQueried`, `SessionAttachQueried`, `SessionObserveQueried`, `SessionCancelQueried`, `SessionAnswerQueried`, `JobListQueried` | Same name without `Queried` |
| `SessionPromptAnswered`, `SessionProcessesAnswered`, `SessionBackgroundListAnswered`, `SessionMcpAnswered`, `SessionMcpReloadAnswered` | Same name without `Answered` |
| `DaemonNotification::SessionEventEnvelope` | `DaemonNotification::SessionEvent` |
| `EndedBackgroundWork::process_title` | `EndedBackgroundWork::work.process_title` |
| `ProviderEntry::methods`, `SignInMethod` | `ProviderEntry::setup`, `ProviderOffer` |
| `AuthKind::Keyless` | Removed |
| `CliProxyApi…` types, `AUTH_CLIPROXYAPI_GET` and `AUTH_CLIPROXYAPI_SET` | `ProviderSetup` |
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
| `Service::answer_session_background_list` | `list_session_background` |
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
| `load_kimi_tokens` | `AccountSignIn::tokens`, which reads `KIMI_ACCESS_TOKEN` first |
| `save_kimi_tokens` | `AccountSignIn::save` |
| `save_refreshed_kimi_tokens` | `AccountSignIn::save_renewed` |
| `refresh_kimi_tokens` | `AccountSignIn::renew` |
| `KIMI_TOKENS_ACCOUNT` | `AccountSignIn::account` |
| `ProviderAuthKind::KimiOAuth` | `ProviderAuthKind::Account` |
| `ProviderAuthKind::BearerCredential` | `ProviderAuthKind::BrowserKey` |
| `BrowserOAuthFlow`, `BearerCredentialAcquisition` | `BrowserKeyLogin` |
| `SystemOneLimits::TYPESAFE` | `ProviderDescriptor::system_one_limits` |
| `ProviderDescriptor::effective_context_fallback` | Removed |
| `generic_login_method_prompt` | Removed |
