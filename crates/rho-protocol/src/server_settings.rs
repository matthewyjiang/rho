//! The settings part of the daemon's protocol: `rho/config/*` (#1720),
//! `rho/model/*`, the models a model setting may take, `rho/mcp/list`
//! and `rho/hooks/list`, the MCP servers and hooks the configuration sets
//! up, `rho/hooks/file/*`, the user's hooks file as text,
//! `rho/hooks/config/*`, a hooks file one hook at a time,
//! `rho/instructions/file/*`, `rho/prompt_templates/*` and
//! `rho/model_prompts/*`, the user's global instructions, prompt templates
//! and per-model prompts,
//! `rho/skills/*`, the skills and the user's own,
//! `rho/agents/*`, the agents and the user's agent files,
//! `rho/extensions/*`, reviewing, approving and configuring extensions,
//! `rho/plugins/*`, the agent plugins and managing them,
//! `rho/shared/*`, a person's shared settings, and
//! `rho/sync/*`, copying saved keys to another daemon sealed. The
//! [`SettingsService`] methods every [`crate::Service`] answers, and
//! forwarding a namespace's changes, or the models', once a client reads
//! them.

use std::{future::Future, sync::Arc};

use tokio::sync::watch::Receiver;

use crate::methods::*;
use crate::{
    forward::{ConfigWatch, Forwarders, ModelWatch},
    login_relay::LoginStream,
    server_codec::{encode_result, unsupported},
    server_outbox::Responder,
    ErrorCode, RpcError,
};

/// The daemon's answers to `rho/config/*`, `rho/provider/setup`, `rho/model/*`, `rho/mcp/list`,
/// `rho/mcp/config/*`, `rho/mcp/secret/*`, `rho/mcp/probe`, `rho/mcp/login*`, `rho/hooks/list`, `rho/hooks/file/*`,
/// `rho/hooks/config/*`, `rho/instructions/file/*`, `rho/prompt_templates/*`,
/// `rho/model_prompts/*`, `rho/skills/*`, `rho/agents/*`, `rho/extensions/*`,
/// `rho/plugins/*`, `rho/shared/*`, and `rho/sync/*`, which
/// [`crate::Service`] requires. Calls run as [`crate::Service`]'s do: each
/// in its own task, overlapping within a connection and across
/// connections. Each method answers [`crate::ErrorCode::MethodNotFound`]
/// unless overridden, so a daemon without settings implements none of
/// them.
pub trait SettingsService: Send + Sync {
    /// Submit an offered form or start its interactive login. Return a stream
    /// only for `LoginStarted`, with the same lifetime as [`crate::Service::login`].
    fn setup_provider(
        &self,
        params: ProviderSetupParams,
    ) -> impl Future<Output = Result<(ProviderSetupResponse, Option<LoginStream>), RpcError>> + Send
    {
        let _ = params;
        unsupported(PROVIDER_SETUP)
    }

    /// Remove the override for future child sessions. See [`SESSION_STARTED_INHERIT`].
    fn inherit_started_sessions(
        &self,
        _params: SessionStartedInheritParams,
    ) -> impl Future<Output = Result<SessionStartedInheritResponse, RpcError>> + Send {
        unsupported(SESSION_STARTED_INHERIT)
    }

    /// Save where a person put a session and tell the clients attached to it. See [`SESSION_PLACE`].
    fn place_session(
        &self,
        _params: SessionPlaceParams,
    ) -> impl Future<Output = Result<SessionPlaceResponse, RpcError>> + Send {
        unsupported(SESSION_PLACE)
    }

    /// Subscribe before reading the snapshot so changes during the read
    /// still trigger [`SHARED_CHANGED`].
    fn shared_get(
        &self,
        _params: SharedGetParams,
    ) -> impl Future<Output = Result<(SharedSetup, Receiver<()>), RpcError>> + Send {
        unsupported(SHARED_GET)
    }

    /// Start sharing here. See [`SHARED_START`].
    fn shared_start(
        &self,
        _params: SharedStartParams,
    ) -> impl Future<Output = Result<SharedSetup, RpcError>> + Send {
        unsupported(SHARED_START)
    }

    /// Leave the shared setup. See [`SHARED_STOP`].
    fn shared_stop(
        &self,
        _params: SharedStopParams,
    ) -> impl Future<Output = Result<SharedStopResponse, RpcError>> + Send {
        unsupported(SHARED_STOP)
    }

    /// Make or deliver a change. See [`SHARED_SET`].
    fn shared_set(
        &self,
        _params: SharedSetParams,
    ) -> impl Future<Output = Result<SharedItem, RpcError>> + Send {
        unsupported(SHARED_SET)
    }

    /// Handles [`SHARED_SET`] as [`Self::shared_set`] does, with the value the
    /// person saw here ([`SharedSetQuery::replaces`]). By default,
    /// [`Self::shared_set`] with the params alone, so nothing is checked. A
    /// service that checks it, and does the rest, names
    /// [`crate::methods::DaemonFeature::SharedChecks`].
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): fold SharedSetQuery::replaces into SharedSetParams::Edit and remove SharedSetQuery, SharedSetQueried and SettingsService::shared_set_query.
    fn shared_set_query(
        &self,
        query: SharedSetQuery,
    ) -> impl Future<Output = Result<SharedItem, RpcError>> + Send {
        self.shared_set(query.params)
    }

    /// Pin a local override. See [`SHARED_ONLY_HERE`].
    fn shared_only_here(
        &self,
        _params: SharedOnlyHereParams,
    ) -> impl Future<Output = Result<SharedItem, RpcError>> + Send {
        unsupported(SHARED_ONLY_HERE)
    }

    /// Accept the shared value and its effects here. See [`SHARED_FOLLOW`].
    fn shared_follow(
        &self,
        _params: SharedFollowParams,
    ) -> impl Future<Output = Result<SharedItem, RpcError>> + Send {
        unsupported(SHARED_FOLLOW)
    }

    /// Local CLIProxyAPI monitor setup. See [`LIMITS_CLIPROXYAPI_GET`].
    fn get_monitor(
        &self,
        _connection: crate::ConnectionId,
        _params: MonitorGetParams,
    ) -> impl Future<Output = Result<MonitorGetResponse, RpcError>> + Send {
        unsupported(LIMITS_CLIPROXYAPI_GET)
    }

    /// Local CLIProxyAPI monitor setup. See [`LIMITS_CLIPROXYAPI_VALIDATE`].
    fn validate_monitor(
        &self,
        _connection: crate::ConnectionId,
        _params: MonitorValidateParams,
    ) -> impl Future<Output = Result<MonitorValidateResponse, RpcError>> + Send {
        unsupported(LIMITS_CLIPROXYAPI_VALIDATE)
    }

    /// Local CLIProxyAPI monitor setup. See [`LIMITS_CLIPROXYAPI_ENABLE`].
    fn enable_monitor(
        &self,
        _connection: crate::ConnectionId,
        _params: MonitorEnableParams,
    ) -> impl Future<Output = Result<MonitorEnableResponse, RpcError>> + Send {
        unsupported(LIMITS_CLIPROXYAPI_ENABLE)
    }

    /// Previews CLIProxyAPI inference setup without contacting the host.
    fn get_cliproxyapi(
        &self,
        params: CliProxyApiGetParams,
    ) -> impl Future<Output = Result<CliProxyApiGetResponse, RpcError>> + Send {
        let _ = params;
        unsupported(AUTH_CLIPROXYAPI_GET)
    }

    /// Confirms CLIProxyAPI inference setup. Never log the supplied key.
    fn set_cliproxyapi(
        &self,
        params: CliProxyApiSetParams,
    ) -> impl Future<Output = Result<CliProxyApiSetResponse, RpcError>> + Send {
        let _ = params;
        unsupported(AUTH_CLIPROXYAPI_SET)
    }

    /// Answers `rho/config/schema`, every agent setting, unless
    /// [`Self::answer_config_schema`] is overridden.
    fn config_schema(&self) -> impl Future<Output = Result<ConfigSchema, RpcError>> + Send {
        unsupported(CONFIG_SCHEMA)
    }

    /// Answers `rho/config/schema` as [`Self::config_schema`] does, also
    /// naming the settings that take no cap and the automatic ones
    /// ([`ConfigSchemaAnswer`]). By default, the answer of
    /// [`Self::config_schema`], which names none.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): add unlimited: bool to SettingKind::Integer and automatic: bool to SettingSpec, and remove ConfigSchemaAnswer, ConfigSchemaAnswered and SettingsService::answer_config_schema.
    fn answer_config_schema(
        &self,
    ) -> impl Future<Output = Result<ConfigSchemaAnswer, RpcError>> + Send {
        let schema = self.config_schema();
        async move { Ok(ConfigSchemaAnswer::new(schema.await?, Vec::new())) }
    }

    /// Handles `rho/config/register`: replace the client's settings schema.
    fn register_config(
        &self,
        params: ConfigRegisterParams,
    ) -> impl Future<Output = Result<ConfigRegisterResponse, RpcError>> + Send {
        let _ = params;
        unsupported(CONFIG_REGISTER)
    }

    /// Handles `rho/config/get`: the namespace's state, current when this
    /// resolves. The connection answers with it, then sends each later
    /// state's changes as `rho/config/changed` until the client reads the
    /// namespace again or the connection ends.
    fn get_config(
        &self,
        params: ConfigGetParams,
    ) -> impl Future<Output = Result<ConfigWatch, RpcError>> + Send {
        let _ = params;
        unsupported(CONFIG_GET)
    }

    /// Handles `rho/config/set`: write every change, or none, and publish
    /// the new state to the namespace's [`ConfigWatch`]es.
    fn set_config(
        &self,
        params: ConfigSetParams,
    ) -> impl Future<Output = Result<ConfigSetResponse, RpcError>> + Send {
        let _ = params;
        unsupported(CONFIG_SET)
    }

    /// Answers `rho/config/table/get`: one structured table's entries, with
    /// its revision.
    fn get_config_table(
        &self,
        params: ConfigTableGetParams,
    ) -> impl Future<Output = Result<ConfigTableGetResponse, RpcError>> + Send {
        let _ = params;
        unsupported(CONFIG_TABLE_GET)
    }

    /// Handles `rho/config/table/set`: put or remove every entry, or none,
    /// and publish the agent namespace's new state when a setting's value
    /// moved.
    fn set_config_table(
        &self,
        params: ConfigTableSetParams,
    ) -> impl Future<Output = Result<ConfigTableSetResponse, RpcError>> + Send {
        let _ = params;
        unsupported(CONFIG_TABLE_SET)
    }

    /// Handles `rho/model/list`: the models the client may pick, current
    /// when this resolves. The connection answers with them, then sends
    /// each later list that differs as `rho/model/changed` until the client
    /// lists again or the connection ends.
    fn list_models(
        &self,
        params: ModelListParams,
    ) -> impl Future<Output = Result<ModelWatch, RpcError>> + Send {
        let _ = params;
        unsupported(MODEL_LIST)
    }

    /// Select just the credential overrides a later `rho/limits/read` may use
    /// from this connection's model list. Runs in the reader: no I/O.
    fn limits_environment(&self, _models: &ClientEnvironment) -> Option<ClientEnvironment> {
        None
    }

    /// Aggregate this home's recorded requests for a direct frontend, including paired devices.
    fn read_usage_history(
        &self,
        _params: UsageHistoryReadParams,
    ) -> impl Future<Output = Result<UsageHistoryReadResponse, RpcError>> + Send {
        unsupported(USAGE_HISTORY_READ)
    }

    /// Handles local `rho/limits/read`. The second argument comes from this connection's
    /// most recent model list, never from the limits request.
    fn read_limits(
        &self,
        _params: LimitsReadParams,
        _models: Option<ClientEnvironment>,
    ) -> impl Future<Output = Result<LimitsReadResponse, RpcError>> + Send {
        unsupported(LIMITS_READ)
    }

    /// Handles stored limits for a paired frontend. Only include direct providers
    /// when requested. Keep proxy quota anonymous and bound to selectable models.
    /// Hosts supporting [`DaemonFeature::DeviceLimits`] implement this method.
    ///
    /// NEXT_MAJOR(rho-protocol): take LimitsReadParams in read_device_limits and remove read_device_limits_query.
    fn read_device_limits_query(
        &self,
        params: LimitsReadParams,
    ) -> impl Future<Output = Result<LimitsReadResponse, RpcError>> + Send {
        self.read_device_limits(params.refresh)
    }

    /// A paired frontend's proxy-only read on hosts without direct providers.
    fn read_device_limits(
        &self,
        _refresh: Option<LimitsSectionId>,
    ) -> impl Future<Output = Result<LimitsReadResponse, RpcError>> + Send {
        std::future::ready(Err(RpcError::new(
            ErrorCode::LocalOnly,
            "limits are local only",
        )))
    }

    /// Handles `rho/model/refresh`: fetch the provider model lists and the
    /// models.dev catalog again, then publish the new lists to every
    /// [`ModelWatch`].
    fn refresh_models(
        &self,
        params: ModelRefreshParams,
    ) -> impl Future<Output = Result<ModelRefreshResponse, RpcError>> + Send {
        let _ = params;
        unsupported(MODEL_REFRESH)
    }

    /// Answers `rho/mcp/list`: the MCP servers a session would configure,
    /// read without a session or starting a server.
    fn list_mcp_servers(
        &self,
        params: McpListParams,
    ) -> impl Future<Output = Result<McpListResponse, RpcError>> + Send {
        let _ = params;
        unsupported(MCP_LIST)
    }

    /// Answers `rho/hooks/list`: the hooks files a session would load and
    /// the hooks they define, read without a session or running a hook.
    fn list_hooks(
        &self,
        params: HooksListParams,
    ) -> impl Future<Output = Result<HooksListResponse, RpcError>> + Send {
        let _ = params;
        unsupported(HOOKS_LIST)
    }

    /// Answers `rho/hooks/file/get`: the user's hooks file as text, with its
    /// revision.
    fn read_hooks_file(
        &self,
        params: HooksFileGetParams,
    ) -> impl Future<Output = Result<HooksFileGetResponse, RpcError>> + Send {
        let _ = params;
        unsupported(HOOKS_FILE_GET)
    }

    /// Handles `rho/hooks/file/set`: replace or delete the user's hooks file
    /// when the params' revision is current and [`HooksFileSetParams`]' rule
    /// allows it.
    fn write_hooks_file(
        &self,
        params: HooksFileSetParams,
    ) -> impl Future<Output = Result<HooksFileSetResponse, RpcError>> + Send {
        let _ = params;
        unsupported(HOOKS_FILE_SET)
    }

    /// Answers `rho/hooks/config/get`: the hooks of the user's or a
    /// project's hooks file, each as its table, with the file's revision.
    fn read_hooks_config(
        &self,
        params: HooksConfigGetParams,
    ) -> impl Future<Output = Result<HooksConfigGetResponse, RpcError>> + Send {
        let _ = params;
        unsupported(HOOKS_CONFIG_GET)
    }

    /// Handles `rho/hooks/config/set`: put or remove hooks of the user's or
    /// a project's hooks file when the params' revision is current and
    /// [`HooksConfigSetParams`]' rule allows it.
    fn write_hooks_config(
        &self,
        params: HooksConfigSetParams,
    ) -> impl Future<Output = Result<HooksConfigSetResponse, RpcError>> + Send {
        let _ = params;
        unsupported(HOOKS_CONFIG_SET)
    }

    /// Handles `rho/hooks/trust/set`: save whether sessions trust projects'
    /// hooks where their client does not say.
    fn set_hooks_trust(
        &self,
        params: HooksTrustSetParams,
    ) -> impl Future<Output = Result<HooksTrustSetResponse, RpcError>> + Send {
        let _ = params;
        unsupported(HOOKS_TRUST_SET)
    }

    /// Answers `rho/instructions/file/get`: the user's global instructions
    /// as text, with their revision.
    fn read_instructions_file(
        &self,
        params: InstructionsFileGetParams,
    ) -> impl Future<Output = Result<InstructionsFileGetResponse, RpcError>> + Send {
        let _ = params;
        unsupported(INSTRUCTIONS_FILE_GET)
    }

    /// Handles `rho/instructions/file/set`: replace or delete the user's
    /// global instructions when the params' revision is current.
    fn write_instructions_file(
        &self,
        params: InstructionsFileSetParams,
    ) -> impl Future<Output = Result<InstructionsFileSetResponse, RpcError>> + Send {
        let _ = params;
        unsupported(INSTRUCTIONS_FILE_SET)
    }

    /// Answers `rho/prompt_templates/list`: the user's global prompt
    /// templates, and which of them a session would use.
    fn list_prompt_templates(
        &self,
        params: PromptTemplatesListParams,
    ) -> impl Future<Output = Result<PromptTemplatesListResponse, RpcError>> + Send {
        let _ = params;
        unsupported(PROMPT_TEMPLATES_LIST)
    }

    /// Handles `rho/prompt_templates/file/set`: add a global prompt template
    /// file, or edit or rename one when the params' revision is current.
    fn write_prompt_template_file(
        &self,
        params: PromptTemplatesFileSetParams,
    ) -> impl Future<Output = Result<PromptTemplatesFileSetResponse, RpcError>> + Send {
        let _ = params;
        unsupported(PROMPT_TEMPLATES_FILE_SET)
    }

    /// Handles `rho/prompt_templates/file/delete`: delete a global prompt
    /// template file when the params' revision is current.
    fn delete_prompt_template_file(
        &self,
        params: PromptTemplatesFileDeleteParams,
    ) -> impl Future<Output = Result<PromptTemplatesFileDeleteResponse, RpcError>> + Send {
        let _ = params;
        unsupported(PROMPT_TEMPLATES_FILE_DELETE)
    }

    /// Answers `rho/model_prompts/list`: the user's per-model prompts, and
    /// whether each one's model's sessions use it.
    fn list_model_prompts(
        &self,
        params: ModelPromptsListParams,
    ) -> impl Future<Output = Result<ModelPromptsListResponse, RpcError>> + Send {
        let _ = params;
        unsupported(MODEL_PROMPTS_LIST)
    }

    /// Handles `rho/model_prompts/file/set`: add a per-model prompt file, or
    /// edit one when the params' revision is current.
    fn write_model_prompt_file(
        &self,
        params: ModelPromptsFileSetParams,
    ) -> impl Future<Output = Result<ModelPromptsFileSetResponse, RpcError>> + Send {
        let _ = params;
        unsupported(MODEL_PROMPTS_FILE_SET)
    }

    /// Handles `rho/model_prompts/file/delete`: delete a per-model prompt
    /// file when the params' revision is current.
    fn delete_model_prompt_file(
        &self,
        params: ModelPromptsFileDeleteParams,
    ) -> impl Future<Output = Result<ModelPromptsFileDeleteResponse, RpcError>> + Send {
        let _ = params;
        unsupported(MODEL_PROMPTS_FILE_DELETE)
    }

    /// Answers `rho/skills/list`: the skills a session would find, and
    /// which of them it would use.
    fn list_skills(
        &self,
        params: SkillsListParams,
    ) -> impl Future<Output = Result<SkillsListResponse, RpcError>> + Send {
        let _ = params;
        unsupported(SKILLS_LIST)
    }

    /// Answers `rho/skills/file/get`: a listed skill's `SKILL.md`, and the
    /// names of its other files.
    fn read_skill_file(
        &self,
        params: SkillsFileGetParams,
    ) -> impl Future<Output = Result<SkillsFileGetResponse, RpcError>> + Send {
        let _ = params;
        unsupported(SKILLS_FILE_GET)
    }

    /// Handles `rho/skills/file/set`: add one of the user's own skills, or
    /// replace its `SKILL.md` when the params' revision is current.
    fn write_skill_file(
        &self,
        params: SkillsFileSetParams,
    ) -> impl Future<Output = Result<SkillsFileSetResponse, RpcError>> + Send {
        let _ = params;
        unsupported(SKILLS_FILE_SET)
    }

    /// Handles `rho/skills/delete`: delete one of the user's own skills when
    /// the params' revision is current.
    fn delete_skill(
        &self,
        params: SkillsDeleteParams,
    ) -> impl Future<Output = Result<SkillsDeleteResponse, RpcError>> + Send {
        let _ = params;
        unsupported(SKILLS_DELETE)
    }

    /// Answers `rho/agents/list`: the agents a session would load.
    fn list_agents(
        &self,
        params: AgentsListParams,
    ) -> impl Future<Output = Result<AgentsListResponse, RpcError>> + Send {
        let _ = params;
        unsupported(AGENTS_LIST)
    }

    /// Handles `rho/agents/model/set`: set or clear an internal or plugin
    /// agent's model override in `config.toml`.
    fn set_agent_model(
        &self,
        params: AgentsModelSetParams,
    ) -> impl Future<Output = Result<AgentsModelSetResponse, RpcError>> + Send {
        let _ = params;
        unsupported(AGENTS_MODEL_SET)
    }

    /// Answers `rho/agents/file/get`: an agent's definition file as text,
    /// with its revision.
    fn read_agent_file(
        &self,
        params: AgentsFileGetParams,
    ) -> impl Future<Output = Result<AgentsFileGetResponse, RpcError>> + Send {
        let _ = params;
        unsupported(AGENTS_FILE_GET)
    }

    /// Handles `rho/agents/file/set`: replace one of the user's agent files
    /// when the params' revision is current and the text passes the
    /// editor's checks.
    fn write_agent_file(
        &self,
        params: AgentsFileSetParams,
    ) -> impl Future<Output = Result<AgentsFileSetResponse, RpcError>> + Send {
        let _ = params;
        unsupported(AGENTS_FILE_SET)
    }

    /// Handles `rho/agents/file/delete`: delete one of the user's agent
    /// files.
    fn delete_agent_file(
        &self,
        params: AgentsFileDeleteParams,
    ) -> impl Future<Output = Result<AgentsFileDeleteResponse, RpcError>> + Send {
        let _ = params;
        unsupported(AGENTS_FILE_DELETE)
    }

    /// List extensions on this machine without running them. See [`EXTENSIONS_LIST`].
    fn list_extensions(
        &self,
        _params: ExtensionsListParams,
    ) -> impl Future<Output = Result<ExtensionsListResponse, RpcError>> + Send {
        unsupported(EXTENSIONS_LIST)
    }

    /// Resolve a change for review without installing or removing files. See [`EXTENSIONS_PREPARE`].
    fn prepare_extension(
        &self,
        _params: ExtensionsPrepareParams,
    ) -> impl Future<Output = Result<ExtensionsPrepareResponse, RpcError>> + Send {
        unsupported(EXTENSIONS_PREPARE)
    }

    /// Apply the confirmed change only if it still matches the review. See [`EXTENSIONS_APPLY`].
    fn apply_extension(
        &self,
        _params: ExtensionsApplyParams,
    ) -> impl Future<Output = Result<ExtensionsListResponse, RpcError>> + Send {
        unsupported(EXTENSIONS_APPLY)
    }

    /// Approve only the reviewed revision or revoke approval. See [`EXTENSIONS_SET_ENABLED`].
    fn set_extension_enabled(
        &self,
        _params: ExtensionsSetEnabledParams,
    ) -> impl Future<Output = Result<ExtensionsListResponse, RpcError>> + Send {
        unsupported(EXTENSIONS_SET_ENABLED)
    }

    /// Set or reset one extension override. See [`EXTENSIONS_SET_SETTING`].
    fn set_extension_setting(
        &self,
        _params: ExtensionsSetSettingParams,
    ) -> impl Future<Output = Result<ExtensionsListResponse, RpcError>> + Send {
        unsupported(EXTENSIONS_SET_SETTING)
    }

    /// Answers `rho/plugins/list`: the agent plugins a session would find.
    fn list_plugins(
        &self,
        params: PluginsListParams,
    ) -> impl Future<Output = Result<PluginsListResponse, RpcError>> + Send {
        let _ = params;
        unsupported(PLUGINS_LIST)
    }

    /// Handles `rho/plugins/install`: copy, link, or fetch a plugin package
    /// into a plugins root. A git install resolves once `git` finishes, so
    /// an implementation runs it off the async workers.
    fn install_plugin(
        &self,
        params: PluginsInstallParams,
    ) -> impl Future<Output = Result<PluginsInstallResponse, RpcError>> + Send {
        let _ = params;
        unsupported(PLUGINS_INSTALL)
    }

    /// Handles `rho/plugins/update`: fetch git-installed plugins again,
    /// resolving once every fetch finishes.
    fn update_plugins(
        &self,
        params: PluginsUpdateParams,
    ) -> impl Future<Output = Result<PluginsUpdateResponse, RpcError>> + Send {
        let _ = params;
        unsupported(PLUGINS_UPDATE)
    }

    /// Handles `rho/plugins/set_enabled`: save a plugin's enable state.
    fn set_plugin_enabled(
        &self,
        params: PluginsSetEnabledParams,
    ) -> impl Future<Output = Result<PluginsSetEnabledResponse, RpcError>> + Send {
        let _ = params;
        unsupported(PLUGINS_SET_ENABLED)
    }

    /// Handles `rho/plugins/remove`: delete a plugin's package.
    fn remove_plugin(
        &self,
        params: PluginsRemoveParams,
    ) -> impl Future<Output = Result<PluginsRemoveResponse, RpcError>> + Send {
        let _ = params;
        unsupported(PLUGINS_REMOVE)
    }

    /// Handles `rho/sync/recipient`: issue a one-time key that another
    /// daemon can seal secrets to.
    fn sync_recipient(
        &self,
        params: SyncRecipientParams,
    ) -> impl Future<Output = Result<SyncRecipientResponse, RpcError>> + Send {
        let _ = params;
        unsupported(SYNC_RECIPIENT)
    }

    /// Handles `rho/sync/export`: seal saved secrets to another daemon's
    /// recipient key.
    fn sync_export(
        &self,
        params: SyncExportParams,
    ) -> impl Future<Output = Result<SyncExportResponse, RpcError>> + Send {
        let _ = params;
        unsupported(SYNC_EXPORT)
    }

    /// Handles `rho/sync/compare`: open a bundle sealed to this daemon and
    /// compare its values with this daemon's own.
    fn sync_compare(
        &self,
        params: SyncCompareParams,
    ) -> impl Future<Output = Result<SyncCompareResponse, RpcError>> + Send {
        let _ = params;
        unsupported(SYNC_COMPARE)
    }

    /// Handles `rho/sync/import_keys`: open a bundle sealed to this daemon,
    /// save its keys, and journal what they replaced.
    fn sync_import_keys(
        &self,
        params: SyncImportKeysParams,
    ) -> impl Future<Output = Result<SyncImportKeysResponse, RpcError>> + Send {
        let _ = params;
        unsupported(SYNC_IMPORT_KEYS)
    }

    /// Answers `rho/sync/status`: whether each journaled item changed since
    /// the sync wrote it.
    fn sync_status(
        &self,
        params: SyncStatusParams,
    ) -> impl Future<Output = Result<SyncStatusResponse, RpcError>> + Send {
        let _ = params;
        unsupported(SYNC_STATUS)
    }

    /// Handles `rho/sync/revert`: restore what the sync replaced.
    fn sync_revert(
        &self,
        params: SyncRevertParams,
    ) -> impl Future<Output = Result<SyncRevertResponse, RpcError>> + Send {
        let _ = params;
        unsupported(SYNC_REVERT)
    }

    /// Handles `rho/sync/discard`: forget the sync's journal.
    fn sync_discard(
        &self,
        params: SyncDiscardParams,
    ) -> impl Future<Output = Result<SyncDiscardResponse, RpcError>> + Send {
        let _ = params;
        unsupported(SYNC_DISCARD)
    }

    /// Answers `rho/mcp/config/get`: the servers of `[mcp.servers]`, without
    /// their secret values.
    fn mcp_config_get(
        &self,
        params: McpConfigGetParams,
    ) -> impl Future<Output = Result<McpConfigGetResponse, RpcError>> + Send {
        let _ = params;
        unsupported(MCP_CONFIG_GET)
    }

    /// Handles `rho/mcp/config/set`: put or remove servers, filling their
    /// secrets from the target's own values or a sealed bundle.
    fn mcp_config_set(
        &self,
        params: McpConfigSetParams,
    ) -> impl Future<Output = Result<McpConfigSetResponse, RpcError>> + Send {
        let _ = params;
        unsupported(MCP_CONFIG_SET)
    }

    /// Handles `rho/mcp/secret/status`: check for a stored value without returning it.
    fn mcp_secret_status(
        &self,
        params: McpSecretStatusParams,
    ) -> impl Future<Output = Result<McpSecretStatusResponse, RpcError>> + Send {
        let _ = params;
        unsupported(MCP_SECRET_STATUS)
    }

    /// Handles `rho/mcp/secret/set`: store a server's secret in the
    /// daemon's own credential store.
    fn mcp_secret_set(
        &self,
        params: McpSecretSetParams,
    ) -> impl Future<Output = Result<McpSecretSetResponse, RpcError>> + Send {
        let _ = params;
        unsupported(MCP_SECRET_SET)
    }

    /// Handles `rho/mcp/probe`: start one server, list its tools, and stop
    /// it, storing nothing.
    fn mcp_probe(
        &self,
        params: McpProbeParams,
    ) -> impl Future<Output = Result<McpProbeResponse, RpcError>> + Send {
        let _ = params;
        unsupported(MCP_PROBE)
    }

    /// Handles `rho/mcp/login`: start an MCP server's OAuth sign-in in a
    /// task the service owns, which sends its prompt and end through the
    /// [`crate::LoginRelay`] whose [`crate::LoginStream`] this returns, as
    /// [`crate::Service::login`] does. `rho/auth/login_cancel` stops it.
    fn mcp_login(
        &self,
        params: McpLoginParams,
    ) -> impl Future<Output = Result<(McpLoginResponse, LoginStream), RpcError>> + Send {
        let _ = params;
        unsupported(MCP_LOGIN)
    }

    /// Handles `rho/mcp/login/complete`: hand a login the redirect its
    /// client's listener received, without waiting for the exchange.
    fn complete_mcp_login(
        &self,
        params: McpLoginCompleteParams,
    ) -> impl Future<Output = Result<McpLoginCompleteResponse, RpcError>> + Send {
        let _ = params;
        unsupported(MCP_LOGIN_COMPLETE)
    }

    /// Handles `rho/mcp/secret/delete`: delete a server's stored secret.
    fn mcp_secret_delete(
        &self,
        params: McpSecretDeleteParams,
    ) -> impl Future<Output = Result<McpSecretDeleteResponse, RpcError>> + Send {
        let _ = params;
        unsupported(MCP_SECRET_DELETE)
    }
}

/// A read that subscribes its connection to the state it read.
pub(crate) enum WatchRequest {
    Shared(SharedGetParams),
    Config(ConfigGetParams),
    Models(ModelListParams),
}

/// Answers a watching read through `responder`, then forwards the state's
/// changes through `forwarders`.
pub(crate) async fn watch<Svc: SettingsService>(
    service: &Svc,
    request: WatchRequest,
    responder: Responder,
    forwarders: &Arc<Forwarders>,
) {
    let outbox = responder.outbox.clone();
    match request {
        WatchRequest::Shared(params) => match service.shared_get(params).await {
            Ok((setup, receiver)) => forwarders.watch_shared(receiver, outbox, move || {
                responder.send(encode_result::<SharedGet>(&setup));
            }),
            Err(error) => responder.send(Err(error)),
        },
        WatchRequest::Config(params) => {
            let namespace = params.namespace.clone();
            match service.get_config(params).await {
                Ok(watch) => forwarders.watch_config(namespace, watch, outbox, move |state| {
                    responder.send(encode_result::<ConfigGet>(state));
                }),
                Err(error) => responder.send(Err(error)),
            }
        }
        WatchRequest::Models(params) => match service.list_models(params).await {
            Ok(watch) => forwarders.watch_models(watch, outbox, move |list| {
                responder.send(encode_result::<ModelListMethod>(list));
            }),
            Err(error) => responder.send(Err(error)),
        },
    }
}
