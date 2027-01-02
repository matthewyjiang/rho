//! The daemon's side of `rho/config/*`, `rho/provider/setup`, `rho/models/*`, `rho/mcp/*`,
//! `rho/hooks/*`, `rho/instructions/*`, `rho/prompt_templates/*`,
//! `rho/skills/*`, `rho/agents/*`, `rho/extensions/*`, `rho/plugins/*`, and `rho/sync/*`:
//! each method hands its request to the module that owns it.

use super::*;
use rho_protocol::methods::{
    SharedFollowParams, SharedGetParams, SharedItem, SharedOnlyHereParams, SharedSetQuery,
    SharedSetup, SharedStartParams, SharedStopParams, SharedStopResponse,
};

fn extension_error(error: anyhow::Error) -> RpcError {
    let code = if error.is::<std::io::Error>() {
        rho_protocol::ErrorCode::InternalError
    } else {
        rho_protocol::ErrorCode::InvalidParams
    };
    RpcError::new(code, error.to_string())
}

async fn extension_inventory(
    work: impl FnOnce() -> anyhow::Result<ExtensionsListResponse> + Send + 'static,
) -> Result<ExtensionsListResponse, RpcError> {
    rho_sessions::blocking::host_work(move || {
        let mut inventory = work().map_err(extension_error)?;
        inventory.project = inventory.project.as_deref().map(text_file::shown);
        for entry in &mut inventory.entries {
            entry.path = entry.path.as_deref().map(text_file::shown);
        }
        text_file::fitting(inventory, || "the extensions".to_owned())
    })
    .await?
}

impl SettingsService for DaemonHost {
    async fn setup_provider(
        &self,
        params: ProviderSetupParams,
    ) -> Result<(ProviderSetupResponse, Option<LoginStream>), RpcError> {
        // Boxed: a debug build would keep two whole configs on the stack.
        Box::pin(providers::setup(self, params)).await
    }

    async fn place_session(
        &self,
        params: SessionPlaceParams,
    ) -> Result<SessionPlaceResponse, RpcError> {
        self.sessions.place(params).await
    }

    async fn inherit_started_sessions(
        &self,
        params: SessionStartedInheritParams,
    ) -> Result<SessionStartedInheritResponse, RpcError> {
        self.sessions.inherit_started_sessions(params).await
    }

    async fn shared_get(
        &self,
        _: SharedGetParams,
    ) -> Result<(SharedSetup, tokio::sync::watch::Receiver<()>), RpcError> {
        let changes = self.shared_setup.changed();
        Ok((self.shared_setup.get().await?, changes))
    }

    async fn shared_start(&self, _: SharedStartParams) -> Result<SharedSetup, RpcError> {
        self.shared_setup.start().await
    }

    async fn shared_stop(&self, params: SharedStopParams) -> Result<SharedStopResponse, RpcError> {
        self.shared_setup.stop(params).await
    }

    async fn shared_set_query(&self, query: SharedSetQuery) -> Result<SharedItem, RpcError> {
        self.shared_setup.set(query).await
    }

    async fn shared_only_here(&self, params: SharedOnlyHereParams) -> Result<SharedItem, RpcError> {
        self.shared_setup.only_here(params).await
    }

    async fn shared_follow(&self, params: SharedFollowParams) -> Result<SharedItem, RpcError> {
        self.shared_setup.follow(params).await
    }

    async fn get_monitor(
        &self,
        owner: rho_protocol::ConnectionId,
        params: MonitorGetParams,
    ) -> Result<MonitorGetResponse, RpcError> {
        self.monitor.get(owner, params).await
    }

    async fn validate_monitor(
        &self,
        owner: rho_protocol::ConnectionId,
        params: MonitorValidateParams,
    ) -> Result<MonitorValidateResponse, RpcError> {
        self.monitor.validate(owner, params).await
    }

    async fn enable_monitor(
        &self,
        owner: rho_protocol::ConnectionId,
        params: MonitorEnableParams,
    ) -> Result<MonitorEnableResponse, RpcError> {
        self.monitor.enable(owner, params).await
    }

    async fn get_cliproxyapi(
        &self,
        params: CliProxyApiGetParams,
    ) -> Result<CliProxyApiGetResponse, RpcError> {
        cliproxyapi::get(params, self.store_environment).await
    }

    async fn set_cliproxyapi(
        &self,
        params: CliProxyApiSetParams,
    ) -> Result<CliProxyApiSetResponse, RpcError> {
        cliproxyapi::set(params, self.store_environment, &self.sessions).await
    }

    async fn answer_config_schema(&self) -> Result<ConfigSchemaAnswer, RpcError> {
        Ok(self.sessions.settings().schema())
    }

    async fn register_config(
        &self,
        params: ConfigRegisterParams,
    ) -> Result<ConfigRegisterResponse, RpcError> {
        self.sessions.settings().register(params).await
    }

    async fn get_config(&self, params: ConfigGetParams) -> Result<ConfigWatch, RpcError> {
        self.sessions.settings().get(params).await
    }

    async fn set_config(&self, params: ConfigSetParams) -> Result<ConfigSetResponse, RpcError> {
        self.sessions.settings().set(params).await
    }

    async fn get_config_table(
        &self,
        params: ConfigTableGetParams,
    ) -> Result<ConfigTableGetResponse, RpcError> {
        self.sessions.settings().get_table(params).await
    }

    async fn set_config_table(
        &self,
        params: ConfigTableSetParams,
    ) -> Result<ConfigTableSetResponse, RpcError> {
        self.sessions.settings().set_table(params).await
    }

    fn limits_environment(&self, models: &ClientEnvironment) -> Option<ClientEnvironment> {
        limits::project(models)
    }

    async fn read_usage_history(
        &self,
        params: rho_protocol::UsageHistoryReadParams,
    ) -> Result<rho_protocol::UsageHistoryReadResponse, RpcError> {
        let permit = Arc::clone(&self.history_reads)
            .try_acquire_owned()
            .map_err(|_| {
                RpcError::new(
                    rho_protocol::ErrorCode::InternalError,
                    format!(
                        "usage history busy: requested 1 scan, all {HISTORY_READS} slots in use"
                    ),
                )
            })?;
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            rho_sessions::usage::report::load_usage_history(
                &rho_sessions::paths::usage_database_path()?,
                params.period,
                chrono::Utc::now().timestamp_millis(),
            )
        })
        .await
        .ok()
        .and_then(Result::ok)
        .ok_or_else(|| {
            RpcError::new(
                rho_protocol::ErrorCode::InternalError,
                "usage history unavailable",
            )
        })
    }

    async fn read_limits(
        &self,
        params: LimitsReadParams,
        models: Option<ClientEnvironment>,
    ) -> Result<LimitsReadResponse, RpcError> {
        limits::read(&self.limits, params, models, limits::Audience::Local).await
    }

    async fn read_device_limits_query(
        &self,
        params: LimitsReadParams,
    ) -> Result<LimitsReadResponse, RpcError> {
        if !params.include_direct {
            return self.limits.read_device(params.refresh).await;
        }
        limits::read(
            &self.limits,
            params,
            /*models*/ None,
            limits::Audience::Device,
        )
        .await
    }

    async fn list_models(&self, params: ModelListParams) -> Result<ModelWatch, RpcError> {
        models::watch(params, &self.sessions).await
    }

    async fn refresh_models(
        &self,
        params: ModelRefreshParams,
    ) -> Result<ModelRefreshResponse, RpcError> {
        models::refresh(params, &self.sessions).await
    }

    async fn list_mcp_servers(&self, params: McpListParams) -> Result<McpListResponse, RpcError> {
        configured::mcp(params, self.sessions.settings()).await
    }

    async fn list_hooks(&self, params: HooksListParams) -> Result<HooksListResponse, RpcError> {
        configured::hooks(params, self.sessions.settings()).await
    }

    async fn read_hooks_file(
        &self,
        _params: HooksFileGetParams,
    ) -> Result<HooksFileGetResponse, RpcError> {
        hooks_file::get(&self.hooks_store)
    }

    async fn write_hooks_file(
        &self,
        params: HooksFileSetParams,
    ) -> Result<HooksFileSetResponse, RpcError> {
        hooks_file::set(&self.hooks_store, params).await
    }

    async fn read_hooks_config(
        &self,
        params: HooksConfigGetParams,
    ) -> Result<HooksConfigGetResponse, RpcError> {
        hooks_config::get(&self.hooks_store, params)
    }

    async fn write_hooks_config(
        &self,
        params: HooksConfigSetParams,
    ) -> Result<HooksConfigSetResponse, RpcError> {
        hooks_config::set(&self.hooks_store, params).await
    }

    async fn set_hooks_trust(
        &self,
        params: HooksTrustSetParams,
    ) -> Result<HooksTrustSetResponse, RpcError> {
        self.sessions.set_hooks_trust(params.trusted).await?;
        Ok(HooksTrustSetResponse::default())
    }

    async fn read_instructions_file(
        &self,
        _params: InstructionsFileGetParams,
    ) -> Result<InstructionsFileGetResponse, RpcError> {
        self.global_files.read_instructions().await
    }

    async fn write_instructions_file(
        &self,
        params: InstructionsFileSetParams,
    ) -> Result<InstructionsFileSetResponse, RpcError> {
        self.global_files.write_instructions(params).await
    }

    async fn list_prompt_templates(
        &self,
        params: PromptTemplatesListParams,
    ) -> Result<PromptTemplatesListResponse, RpcError> {
        self.global_files
            .list_templates(params, self.sessions.settings())
            .await
    }

    async fn write_prompt_template_file(
        &self,
        params: PromptTemplatesFileSetParams,
    ) -> Result<PromptTemplatesFileSetResponse, RpcError> {
        self.global_files.write_template(params).await
    }

    async fn delete_prompt_template_file(
        &self,
        params: PromptTemplatesFileDeleteParams,
    ) -> Result<PromptTemplatesFileDeleteResponse, RpcError> {
        self.global_files.delete_template(params).await
    }

    async fn list_model_prompts(
        &self,
        _params: ModelPromptsListParams,
    ) -> Result<ModelPromptsListResponse, RpcError> {
        self.global_files.list_model_prompts().await
    }

    async fn write_model_prompt_file(
        &self,
        params: ModelPromptsFileSetParams,
    ) -> Result<ModelPromptsFileSetResponse, RpcError> {
        self.global_files.write_model_prompt(params).await
    }

    async fn delete_model_prompt_file(
        &self,
        params: ModelPromptsFileDeleteParams,
    ) -> Result<ModelPromptsFileDeleteResponse, RpcError> {
        self.global_files.delete_model_prompt(params).await
    }

    async fn list_skills(&self, params: SkillsListParams) -> Result<SkillsListResponse, RpcError> {
        skills::Skills::list(params).await
    }

    async fn read_skill_file(
        &self,
        params: SkillsFileGetParams,
    ) -> Result<SkillsFileGetResponse, RpcError> {
        skills::Skills::read(params).await
    }

    async fn write_skill_file(
        &self,
        params: SkillsFileSetParams,
    ) -> Result<SkillsFileSetResponse, RpcError> {
        self.skills.write(params).await
    }

    async fn delete_skill(
        &self,
        params: SkillsDeleteParams,
    ) -> Result<SkillsDeleteResponse, RpcError> {
        self.skills.delete(params).await
    }

    async fn list_agents(&self, params: AgentsListParams) -> Result<AgentsListResponse, RpcError> {
        agents::list(params, self.sessions.settings()).await
    }

    async fn set_agent_model(
        &self,
        params: AgentsModelSetParams,
    ) -> Result<AgentsModelSetResponse, RpcError> {
        agents::set_model(params, self.sessions.settings()).await
    }

    async fn read_agent_file(
        &self,
        params: AgentsFileGetParams,
    ) -> Result<AgentsFileGetResponse, RpcError> {
        agents_file::get(params).await
    }

    async fn write_agent_file(
        &self,
        params: AgentsFileSetParams,
    ) -> Result<AgentsFileSetResponse, RpcError> {
        agents_file::set(params, &self.sessions).await
    }

    async fn delete_agent_file(
        &self,
        params: AgentsFileDeleteParams,
    ) -> Result<AgentsFileDeleteResponse, RpcError> {
        agents_file::delete(params, &self.sessions).await
    }

    async fn list_extensions(
        &self,
        params: ExtensionsListParams,
    ) -> Result<ExtensionsListResponse, RpcError> {
        extension_inventory(move || rho_sessions::extensions::list(params.workspace.as_deref()))
            .await
    }

    async fn prepare_extension(
        &self,
        params: ExtensionsPrepareParams,
    ) -> Result<ExtensionsPrepareResponse, RpcError> {
        rho_sessions::blocking::host_work(move || {
            let mut response =
                rho_sessions::extensions::prepare(params).map_err(extension_error)?;
            match &mut response {
                ExtensionsPrepareResponse::Review { preview } => {
                    preview.destination = text_file::shown(&preview.destination);
                    preview.settings_path = preview.settings_path.as_deref().map(text_file::shown);
                }
                ExtensionsPrepareResponse::Edited { path, .. } => *path = text_file::shown(path),
                _ => {}
            }
            text_file::fitting(response, || "the extensions".to_owned())
        })
        .await?
    }

    async fn apply_extension(
        &self,
        params: ExtensionsApplyParams,
    ) -> Result<ExtensionsListResponse, RpcError> {
        extension_inventory(move || rho_sessions::extensions::apply_install(params)).await
    }

    async fn set_extension_enabled(
        &self,
        params: ExtensionsSetEnabledParams,
    ) -> Result<ExtensionsListResponse, RpcError> {
        extension_inventory(move || rho_sessions::extensions::apply(params)).await
    }

    async fn set_extension_setting(
        &self,
        params: ExtensionsSetSettingParams,
    ) -> Result<ExtensionsListResponse, RpcError> {
        extension_inventory(move || rho_sessions::extensions::set_setting(params)).await
    }

    async fn list_plugins(
        &self,
        params: PluginsListParams,
    ) -> Result<PluginsListResponse, RpcError> {
        self.plugins.list(params).await
    }

    async fn install_plugin(
        &self,
        params: PluginsInstallParams,
    ) -> Result<PluginsInstallResponse, RpcError> {
        self.plugins.install(params).await
    }

    async fn update_plugins(
        &self,
        params: PluginsUpdateParams,
    ) -> Result<PluginsUpdateResponse, RpcError> {
        self.plugins.update(params).await
    }

    async fn set_plugin_enabled(
        &self,
        params: PluginsSetEnabledParams,
    ) -> Result<PluginsSetEnabledResponse, RpcError> {
        self.plugins.set_enabled(params).await
    }

    async fn remove_plugin(
        &self,
        params: PluginsRemoveParams,
    ) -> Result<PluginsRemoveResponse, RpcError> {
        self.plugins.remove(params).await
    }

    async fn sync_recipient(
        &self,
        _params: SyncRecipientParams,
    ) -> Result<SyncRecipientResponse, RpcError> {
        Ok(self.sync.recipient())
    }

    async fn sync_export(&self, params: SyncExportParams) -> Result<SyncExportResponse, RpcError> {
        self.sync.export(params, self.sessions.settings()).await
    }

    async fn sync_compare(
        &self,
        params: SyncCompareParams,
    ) -> Result<SyncCompareResponse, RpcError> {
        self.sync.compare(params, self.sessions.settings()).await
    }

    async fn sync_import_keys(
        &self,
        params: SyncImportKeysParams,
    ) -> Result<SyncImportKeysResponse, RpcError> {
        self.sync.import_keys(params, &self.sessions).await
    }

    async fn sync_status(&self, params: SyncStatusParams) -> Result<SyncStatusResponse, RpcError> {
        self.sync.status(params, self.sessions.settings()).await
    }

    async fn sync_revert(&self, params: SyncRevertParams) -> Result<SyncRevertResponse, RpcError> {
        let reverted = self.sync.revert(params, self.sessions.settings()).await?;
        if reverted.key_restored {
            auth::credentials_changed(&self.sessions).await;
        }
        Ok(reverted.response)
    }

    async fn sync_discard(
        &self,
        params: SyncDiscardParams,
    ) -> Result<SyncDiscardResponse, RpcError> {
        self.sync.discard(params).await
    }

    async fn mcp_config_get(
        &self,
        _params: McpConfigGetParams,
    ) -> Result<McpConfigGetResponse, RpcError> {
        self.sessions.settings().mcp_config().await
    }

    async fn mcp_config_set(
        &self,
        params: McpConfigSetParams,
    ) -> Result<McpConfigSetResponse, RpcError> {
        self.sync.set_mcp(params, self.sessions.settings()).await
    }

    async fn mcp_secret_status(
        &self,
        params: McpSecretStatusParams,
    ) -> Result<McpSecretStatusResponse, RpcError> {
        let _held = self.sync.hold_stored_secrets().await;
        mcp_secrets::status(params).await
    }

    async fn mcp_secret_set(
        &self,
        params: McpSecretSetParams,
    ) -> Result<McpSecretSetResponse, RpcError> {
        let _held = self.sync.hold_stored_secrets().await;
        mcp_secrets::set(params, self.sessions.settings()).await
    }

    async fn mcp_probe(&self, params: McpProbeParams) -> Result<McpProbeResponse, RpcError> {
        mcp_probe::probe(params, self.sessions.settings()).await
    }

    async fn mcp_login(
        &self,
        params: McpLoginParams,
    ) -> Result<(McpLoginResponse, LoginStream), RpcError> {
        mcp_logins::start(
            &self.logins,
            params,
            self.sessions.settings(),
            Arc::clone(&self.sessions),
        )
        .await
    }

    async fn complete_mcp_login(
        &self,
        params: McpLoginCompleteParams,
    ) -> Result<McpLoginCompleteResponse, RpcError> {
        self.logins.complete(params)
    }

    async fn mcp_secret_delete(
        &self,
        params: McpSecretDeleteParams,
    ) -> Result<McpSecretDeleteResponse, RpcError> {
        let _held = self.sync.hold_stored_secrets().await;
        mcp_secrets::delete(params).await
    }
}
