use std::sync::Arc;

use tracing::Instrument;

use rho_protocol::TurnErrorKind;

use super::{
    agent_binding::{AgentRole, BoundAgent},
    automation::with_shell_login,
    session_runtime::failure_kind,
};

#[path = "cli_config_draft.rs"]
mod draft;
use draft::CliDraft;
pub(super) use draft::ProviderWithoutModel;
use {
    crate::cli::{Cli, Command},
    crate::config::{
        provider_auth_with_credentials, provider_auths_with_credentials, unchosen_auth, Config,
        ConversationModel, ProviderConfigs,
    },
    crate::diagnostics::RuntimeDiagnostics,
    crate::model_aliases::ResolvedModelReference,
    rho_providers::credentials::{self, CredentialStore},
    rho_providers::model::{
        catalog,
        models_dev::{cached_reasoning_capabilities, current_reasoning_capabilities},
        provider_models::{
            cached_provider_model, forget_provider_models,
            provider_model_capabilities_need_refresh, provider_models_are_fresh,
            refresh_provider_models_with_store, ProviderModelEndpoint,
        },
    },
    rho_providers::provider::{self, ProviderAuthKind, ProviderModelSource},
};

pub(super) enum ProviderRefreshStatus {
    NotAttempted,
    Attempted { provider: String },
}

impl ProviderRefreshStatus {
    fn was_attempted_for(&self, provider: &str) -> bool {
        matches!(self, Self::Attempted { provider: attempted } if attempted == provider)
    }
}

pub(super) fn validate(cli: &Cli) -> anyhow::Result<()> {
    if cli.no_save && cli.command.is_some() {
        if matches!(cli.command, Some(Command::Run { .. })) {
            anyhow::bail!("--no-save goes after run: rho run --no-save <PROMPT>");
        }
        anyhow::bail!("--no-save is only supported for interactive sessions");
    }
    if cli.resume.is_some() && cli.command.is_some() {
        anyhow::bail!("--resume is only supported for interactive sessions");
    }
    if cli.continue_latest && cli.command.is_some() {
        anyhow::bail!("--continue is only supported for interactive sessions");
    }
    if cli.agent.is_some() && cli.opens_bot_chat() {
        anyhow::bail!("--agent is not supported with rho bot chat: the bot is its own agent");
    }
    if let Some(prompt) = &cli.prompt {
        if cli.command.is_some() {
            anyhow::bail!("--prompt is only supported for interactive sessions");
        }
        if prompt.trim().is_empty() {
            anyhow::bail!("--prompt requires non-empty prompt text");
        }
    }
    // `rho login` saves through the daemon, under the daemon's config
    // (#1662).
    if let (Some(Command::Login { .. }), Some(_)) = (&cli.command, &cli.config) {
        anyhow::bail!(
            "rho login does not take --config: the rho daemon saves the credential under its own config"
        );
    }
    // `rho acp` sessions run in the rho daemon under its config (#1670);
    // the host picks the model and mode per session.
    if let (Some(Command::Acp(_)), Some(flag)) = (&cli.command, config_flags(cli).first()) {
        anyhow::bail!(
            "rho acp does not take {flag}: its sessions run in the rho daemon, under its own config; choose the model and mode in the ACP host"
        );
    }
    if let Some(Command::Triggers { .. }) = &cli.command {
        let refused = session_flags(cli);
        if !refused.is_empty() {
            anyhow::bail!(
                "rho triggers does not take {}: the sessions triggers open use the workspace's config",
                refused.join(", ")
            );
        }
    }
    if let Some(Command::Run { detach: true, .. }) = &cli.command {
        if let Err(refused) = super::detach::detach_flags(cli) {
            anyhow::bail!(super::detach::refusal(&refused));
        }
    }
    Ok(())
}

/// The flags given that change the config a session opens with, which only a
/// command that opens one itself can honor.
pub(super) fn config_flags(cli: &Cli) -> Vec<&'static str> {
    given([
        ("--provider", cli.provider.is_some()),
        ("--model", cli.model.is_some()),
        ("--config", cli.config.is_some()),
        ("--auth", cli.auth.is_some()),
        ("--reasoning", cli.reasoning.is_some()),
        ("--permission-mode", cli.permission_mode.is_some()),
        ("--save", cli.save),
    ])
}

/// The flags given that are for a session, beside those [`validate`] refuses
/// with any command.
fn session_flags(cli: &Cli) -> Vec<&'static str> {
    // Each by name, so that a new one is refused or left out on purpose.
    let Cli {
        agent,
        add_dirs,
        no_tools,
        no_system_prompt,
        no_subagents,
        minimal,
        // In `config_flags`.
        provider: _,
        model: _,
        config: _,
        auth: _,
        reasoning: _,
        permission_mode: _,
        save: _,
        // Refused in `validate` with any command.
        no_save: _,
        resume: _,
        continue_latest: _,
        prompt: _,
        command: _,
    } = cli;
    let mut flags = config_flags(cli);
    flags.extend(given([
        ("--agent", agent.is_some()),
        ("--add-dir", !add_dirs.is_empty()),
        ("--no-tools", *no_tools),
        ("--no-system-prompt", *no_system_prompt),
        ("--no-subagents", *no_subagents),
        ("--minimal", *minimal),
    ]));
    flags
}

fn given<const N: usize>(flags: [(&'static str, bool); N]) -> Vec<&'static str> {
    flags
        .into_iter()
        .filter_map(|(flag, given)| given.then_some(flag))
        .collect()
}

pub(super) async fn refresh_model_cache(
    cli: &Cli,
    config: &Config,
    store: &dyn CredentialStore,
) -> anyhow::Result<ProviderRefreshStatus> {
    forget_models_awaiting_endpoint_login(config);
    let CliTarget {
        provider,
        model: selected_model,
    } = cli_target(cli, config)?;
    // Nothing names a provider: no flag, and no model set up.
    let Some(provider) = provider.as_deref() else {
        return Ok(ProviderRefreshStatus::NotAttempted);
    };
    let explicit_selection = cli.provider.is_some() || cli.model.is_some() || cli.auth.is_some();
    let auth = || match cli.auth.as_deref() {
        Some(auth) => auth.to_string(),
        // Probe with the auth the overrides will select, so a keyed host is
        // not probed anonymously.
        None => {
            let configured = config
                .conversation_model
                .as_ref()
                .map(|chosen| &chosen.auth);
            inferred_auth(
                provider,
                /*model*/ None,
                config.named_auth(provider),
                store,
            )
            .map_or_else(
                || configured.cloned().unwrap_or_default(),
                |profile| profile.auth_id().into(),
            )
        }
    };
    // A host not logged in is never probed: naming it fails with the login
    // hint, and a saved selection is reported unavailable when it builds.
    if let Err(error) = config.providers.require_endpoint_login(provider) {
        if explicit_selection {
            return Err(naming_login(error.into(), provider, &auth()));
        }
        return Ok(ProviderRefreshStatus::NotAttempted);
    }
    if cli.provider.is_none()
        && cli.model.is_none()
        && cli.auth.is_none()
        && !config
            .conversation_model
            .as_ref()
            .is_some_and(|chosen| provider_model_capabilities_need_refresh(provider, &chosen.model))
    {
        return Ok(ProviderRefreshStatus::NotAttempted);
    }
    let endpoint = config.resolved_provider_endpoint(provider);
    let model_endpoint = config.provider_model_endpoint(provider, endpoint.as_ref());
    let auth = auth();
    let attempted = refresh_model_list_for_provider(
        provider,
        &auth,
        selected_model.as_deref(),
        explicit_selection,
        store,
        model_endpoint,
    )
    .await
    .map_err(|error| naming_login(error, provider, &auth))?;
    Ok(if attempted {
        ProviderRefreshStatus::Attempted {
            provider: provider.to_string(),
        }
    } else {
        ProviderRefreshStatus::NotAttempted
    })
}

/// `error`, which stops this command before a session opens, with the shell
/// command that signs in to `auth` when it is an authentication failure of
/// `provider` that leaves that to its client.
pub(super) fn naming_login(error: anyhow::Error, provider: &str, auth: &str) -> anyhow::Error {
    if failure_kind(&error) != TurnErrorKind::Authentication {
        return error;
    }
    anyhow::anyhow!(with_shell_login(format!("{error:#}"), provider, auth))
}

/// Drops cached model lists of built-in hosts that await their endpoint login,
/// so a list fetched before `/login` (or kept after its table was removed)
/// does not keep them in pickers. Failures only log: a stale list is cosmetic.
fn forget_models_awaiting_endpoint_login(config: &Config) {
    for descriptor in provider::builtin_providers() {
        if !config.providers.awaits_endpoint_login(*descriptor) {
            continue;
        }
        if let Err(error) = forget_provider_models(descriptor.name) {
            tracing::warn!(provider = descriptor.name, %error, "could not drop cached models");
        }
    }
}

/// Provider and model a CLI session resolves to once `--auth`, `--model`, and
/// `--provider` apply.
struct CliTarget {
    /// `None` when no flag names one and no model is set up.
    provider: Option<String>,
    /// Bare model id on `provider`; `None` when nothing names one and the
    /// provider has no default.
    model: Option<String>,
}

fn cli_target(cli: &Cli, config: &Config) -> anyhow::Result<CliTarget> {
    let auth_profile = cli_auth_profile(cli)?;
    let model_override = cli
        .model
        .as_deref()
        .map(|reference| effective_model_override(config, reference, cli.provider.as_deref()))
        .transpose()?;
    let provider = auth_profile
        .map(|profile| profile.name)
        .or_else(|| {
            model_override
                .as_ref()
                .and_then(|selection| selection.provider.as_deref())
        })
        .or(cli.provider.as_deref())
        .or_else(|| {
            model_override
                .as_ref()
                .and_then(|selection| split_model_reference(&selection.model))
                .map(|(provider, _)| provider)
        })
        .or_else(|| {
            config
                .conversation_model
                .as_ref()
                .map(|chosen| chosen.provider.as_str())
        });
    let model = model_override
        .as_ref()
        .map(|selection| {
            let model = selection.model.trim();
            provider
                .and_then(|provider| model.strip_prefix(&format!("{provider}/")))
                .unwrap_or(model)
                .to_string()
        })
        .or_else(|| provider.and_then(|provider| selected_model_for_refresh(config, provider)));
    Ok(CliTarget {
        provider: provider.map(str::to_string),
        model,
    })
}

/// Refreshes custom-host model lists for a session that resolves its model up
/// front (automation and ACP).
///
/// Waits only for the host the session will use, and only when its cached list
/// is stale, was never fetched, or lacks the session's model. Every other host,
/// and the session's host when its cache already serves the session, refreshes
/// in the background, so an unreachable host the session does not use cannot
/// delay startup; ACP pickers built later read whatever it caches. Returns the
/// background refresh, if any, which the caller may detach.
pub(super) async fn refresh_custom_provider_models_for_session(
    cli: &Cli,
    config: &Config,
    store: Arc<dyn CredentialStore>,
) -> anyhow::Result<Option<tokio::task::JoinHandle<()>>> {
    let CliTarget { provider, model } = cli_target(cli, config)?;
    let session_needs_models = |provider: &str| {
        !provider_models_are_fresh(provider)
            || model
                .as_deref()
                .is_some_and(|model| cached_provider_model(provider, model).is_none())
    };
    let mut background_hosts = config.providers.clone();
    let awaited_host = provider
        .filter(|provider| session_needs_models(provider))
        .and_then(|provider| background_hosts.take_discovery_host(&provider));
    let background = spawn_custom_provider_models_refresh(background_hosts, Arc::clone(&store));
    if let Some((name, endpoint)) = awaited_host {
        refresh_custom_provider_model_list(&name, &endpoint.base_url, store.as_ref()).await;
    }
    Ok(background)
}

/// Refreshes every custom host in `providers` on a background task. `None`
/// when there are no custom hosts.
pub(super) fn spawn_custom_provider_models_refresh(
    providers: ProviderConfigs,
    store: Arc<dyn CredentialStore>,
) -> Option<tokio::task::JoinHandle<()>> {
    let has_hosts = providers.discovery_hosts().next().is_some();
    has_hosts.then(|| {
        tokio::spawn(
            async move { refresh_custom_provider_models(&providers, store.as_ref()).await }
                .instrument(tracing::info_span!("startup.custom_models")),
        )
    })
}

/// Fetches `/v1/models` for every user-defined OpenAI-compatible host.
///
/// Independent hosts refresh concurrently so one timeout cannot add to another.
async fn refresh_custom_provider_models(
    providers: &ProviderConfigs,
    store: &dyn credentials::CredentialStore,
) {
    futures_util::future::join_all(providers.discovery_hosts().map(|(name, endpoint)| {
        refresh_custom_provider_model_list(name, &endpoint.base_url, store)
    }))
    .await;
}

/// Fetches `/v1/models` for one user-defined host.
///
/// A host with a stored API key is queried with it, so a keyed host does not
/// come back 401 with an empty picker. Failures are ignored so a down host does
/// not block startup. The picker stays empty until the host is reachable or the
/// user refreshes by hand.
async fn refresh_custom_provider_model_list(
    name: &str,
    base_url: &url::Url,
    store: &dyn credentials::CredentialStore,
) {
    let auth = provider::provider_descriptor(name)
        .map(|descriptor| descriptor.discovery_auth(store).id)
        .unwrap_or(provider::KEYLESS_AUTH);
    let _ = refresh_provider_models_with_store(
        name,
        auth,
        store,
        ProviderModelEndpoint::OpenAiCompatible(base_url),
    )
    .await;
}

/// Whether a missing cached default model aborts override application.
#[derive(Clone, Copy, PartialEq, Eq)]
enum CachedModelRequirement {
    /// `rho run`: fail so the user refreshes or passes a cached model.
    Required,
    /// `rho doctor`: keep the named selection so the report can diagnose it.
    Optional,
}

/// Apply CLI provider/model/auth/reasoning overrides in memory.
///
/// Returns whether those overrides changed the effective selection after
/// normalization. Flag presence alone is not enough: identical overrides do not
/// count as a change. Persistence is decided by the caller (only when `--save`
/// is set).
///
/// Without `--auth`, a switched provider takes a mode whose credentials are in
/// `store` (or its `RHO_*` env override), the same way the TUI model picker
/// does, and falls back to the provider default only when none has any.
pub(super) fn apply_overrides(
    config: &mut Config,
    cli: &Cli,
    store: &dyn CredentialStore,
) -> anyhow::Result<bool> {
    apply_cli_overrides(config, cli, store, CachedModelRequirement::Required)
        .map(|applied| applied.changed)
}

/// Same resolution as [`apply_overrides`], including `@alias` checks, but keep
/// going when the target host has no cached models so `rho doctor` can report
/// that host instead of aborting.
pub(super) fn apply_overrides_allowing_empty_cache(
    config: &mut Config,
    cli: &Cli,
    store: &dyn CredentialStore,
) -> anyhow::Result<Option<ProviderWithoutModel>> {
    apply_cli_overrides(config, cli, store, CachedModelRequirement::Optional)
        .map(|applied| applied.provider_without_model)
}

struct AppliedOverrides {
    /// Whether the overrides changed the effective selection.
    changed: bool,
    /// Left `None` once the flags set up a model.
    provider_without_model: Option<ProviderWithoutModel>,
}

fn apply_cli_overrides(
    config: &mut Config,
    cli: &Cli,
    store: &dyn CredentialStore,
    cached_models: CachedModelRequirement,
) -> anyhow::Result<AppliedOverrides> {
    let before = CliSelection::capture(config);
    let mut draft = CliDraft::of(config);
    let mut flags_present = false;
    if let Some(provider) = &cli.provider {
        apply_provider_override(
            &mut draft,
            provider,
            cli.model.is_some(),
            store,
            cached_models,
        )?;
        flags_present = true;
    }
    if let Some(model) = &cli.model {
        apply_model_override(config, &mut draft, model, cli.provider.as_deref(), store)?;
        flags_present = true;
    }
    if let Some(profile) = cli_auth_profile(cli)? {
        let auth = cli
            .auth
            .as_deref()
            .expect("cli_auth_profile is only Some when --auth is set");
        let current = draft.provider().and_then(provider::provider_descriptor);
        if cli.model.is_some()
            || !current.is_some_and(|descriptor| descriptor.shares_auth_family(*profile))
        {
            apply_provider_override(
                &mut draft,
                profile.name,
                cli.model.is_some(),
                store,
                cached_models,
            )?;
        }
        draft.choose_auth(profile.name, auth);
        flags_present = true;
    }
    let provider_without_model = draft.commit(config);
    if let Some(reasoning) = cli.reasoning {
        config.reasoning = reasoning;
        flags_present = true;
    }
    if let Some(permission_mode) = cli.permission_mode {
        config.permission_mode = permission_mode;
        flags_present = true;
    }
    config.normalize_provider_profiles()?;
    Ok(AppliedOverrides {
        changed: flags_present && CliSelection::capture(config) != before,
        provider_without_model,
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct CliSelection {
    /// With its auth's origin, so `--auth` naming the auth that was only
    /// filled in still saves it.
    model: Option<ConversationModel>,
    reasoning: rho_providers::reasoning::ReasoningLevel,
}

impl CliSelection {
    fn capture(config: &Config) -> Self {
        Self {
            model: config.conversation_model.clone(),
            reasoning: config.reasoning,
        }
    }
}

fn cli_auth_profile(cli: &Cli) -> anyhow::Result<Option<&'static provider::ProviderDescriptor>> {
    cli.auth
        .as_deref()
        .map(|auth| {
            provider::provider_descriptor_for_auth(auth)
                .ok_or_else(|| anyhow::anyhow!("unknown auth profile '{auth}'"))
        })
        .transpose()
}

/// Settles `config`'s reasoning level on a level its model offers;
/// whether it moved. With no model set up there are no levels to check:
/// the session that binds on it fails with `ModelRequired`, and an agent's
/// own model is settled once bound.
pub(super) fn normalize_reasoning(
    config: &mut Config,
    source: rho_providers::model::ReasoningRequestSource,
) -> anyhow::Result<bool> {
    let Some(chosen) = &config.conversation_model else {
        return Ok(false);
    };
    let (provider, model) = (&chosen.provider, &chosen.model);
    let capabilities = if source == rho_providers::model::ReasoningRequestSource::Explicit {
        current_reasoning_capabilities(provider, model)
    } else {
        cached_reasoning_capabilities(provider, model)
    };
    let resolution = capabilities.resolve(config.reasoning, source);
    if let rho_providers::model::ReasoningResolution::UnsupportedExplicit(requested) = resolution {
        let supported = capabilities
            .levels()
            .map(|levels| {
                levels
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_else(|| "none".to_string());
        anyhow::bail!(
            "provider '{provider}' model '{model}' does not support reasoning level '{requested}'; supported levels: {supported}"
        );
    }
    if source == rho_providers::model::ReasoningRequestSource::Explicit
        && resolution == rho_providers::model::ReasoningResolution::NotConfigurable
    {
        anyhow::bail!(
            "provider '{provider}' model '{model}' does not expose configurable reasoning"
        );
    }
    Ok(apply_reasoning_resolution(config, resolution))
}

pub(super) async fn prepare_model_metadata(
    config: &Config,
    store: Arc<dyn CredentialStore>,
    provider_refresh: &ProviderRefreshStatus,
) {
    let Some(chosen) = &config.conversation_model else {
        return;
    };
    if needs_startup_capability_refresh(config, chosen, provider_refresh) {
        let config = config.clone();
        let provider = chosen.provider.clone();
        let auth = chosen.auth.clone();
        let runtime = tokio::runtime::Handle::current();
        // Native discovery reads the credential store as it authenticates.
        let result = tokio::task::spawn_blocking(move || {
            let endpoint = config.resolved_provider_endpoint(&provider);
            runtime.block_on(refresh_provider_models_with_store(
                &provider,
                &auth,
                store.as_ref(),
                config.provider_model_endpoint(&provider, endpoint.as_ref()),
            ))
        })
        .await;
        if let Err(error) = result {
            tracing::warn!(%error, "model metadata refresh worker did not finish");
        }
    }
    // models.dev metadata is optional and fetched asynchronously by the TUI.
    // Blocking automation and background-agent startup on the full catalog makes
    // cold or offline launches depend on an unrelated network request. Provider-
    // native discovery remains synchronous above because Kimi and Anthropic use
    // it as the authoritative capability source.
}

/// A bound agent's config, settled for its session, and the diagnostics a
/// session on it reports.
pub(super) struct SettledConfig {
    pub(super) config: Config,
    pub(super) diagnostics: RuntimeDiagnostics,
}

/// Settles `config`, the config a session of `agent` runs with. Every Rho
/// launch settles its bound agent here: the CLI, ACP, subagents, and daemon
/// sessions.
///
/// An auth nothing chose is first settled on the provider's auth that
/// `credentials` can use ([`ConversationModel::settle_inferred_auth`]); a
/// child's stays on the one it was bound on while that has credentials.
///
/// The model's capabilities are fetched when the cache lacks them and
/// `provider_refresh` did not just fetch them, and the reasoning is
/// normalized to what the model supports, or refused when an `Explicit`
/// request does not fit. Custom providers must be active already. The fetch
/// signs in with `credentials`, those of whoever the session runs for.
pub(super) async fn settle_bound_config(
    mut config: Config,
    agent: &BoundAgent,
    credentials: Arc<dyn CredentialStore>,
    provider_refresh: &ProviderRefreshStatus,
    reasoning: rho_providers::model::ReasoningRequestSource,
) -> anyhow::Result<SettledConfig> {
    if let Some(chosen) = &mut config.conversation_model {
        if chosen.auth_origin == crate::config::AuthOrigin::Inferred {
            let provider = chosen.provider.clone();
            let store = Arc::clone(&credentials);
            let auths = crate::credential_store::read_off_workers(move || {
                provider_auths_with_credentials(&provider, store.as_ref())
            })
            .await?;
            match agent.role() {
                AgentRole::InteractiveRoot | AgentRole::DaemonRoot | AgentRole::AutomationRoot => {
                    chosen.settle_inferred_auth(&auths);
                }
                // Bound on its parent's account, or the one its plan froze.
                AgentRole::Delegated | AgentRole::Workflow => {
                    let bound_on = chosen.auth.clone();
                    chosen.keep_inferred_auth(&bound_on, &auths);
                }
            }
        }
    }
    prepare_model_metadata(&config, credentials, provider_refresh).await;
    normalize_reasoning(&mut config, reasoning)?;
    let diagnostics = RuntimeDiagnostics::new(&config);
    diagnostics.update_agent(agent.id().as_str(), &agent.fingerprint().to_string());
    Ok(SettledConfig {
        config,
        diagnostics,
    })
}

fn needs_startup_capability_refresh(
    config: &Config,
    chosen: &ConversationModel,
    provider_refresh: &ProviderRefreshStatus,
) -> bool {
    !provider_refresh.was_attempted_for(&chosen.provider)
        && config
            .providers
            .require_endpoint_login(&chosen.provider)
            .is_ok()
        && provider_model_capabilities_need_refresh(&chosen.provider, &chosen.model)
}

fn apply_reasoning_resolution(
    config: &mut Config,
    resolution: rho_providers::model::ReasoningResolution,
) -> bool {
    let Some(reasoning) = resolution.effective() else {
        return false;
    };
    if reasoning == config.reasoning {
        return false;
    }
    config.reasoning = reasoning;
    true
}

fn apply_provider_override(
    draft: &mut CliDraft,
    provider: &str,
    has_model_override: bool,
    store: &dyn CredentialStore,
    cached_models: CachedModelRequirement,
) -> anyhow::Result<()> {
    let reference_provider = provider;
    let profile = inferred_auth(provider, /*model*/ None, draft.named_auth(), store)
        .ok_or_else(|| anyhow::anyhow!("unknown provider '{provider}' for --provider"))?;
    let provider = profile.provider_name();
    crate::config::ensure_serves_chat(provider)?;
    let model = if has_model_override {
        None
    } else if let Some(model) = catalog::default_model_for_provider(provider) {
        Some(model)
    } else {
        match cached_models {
            CachedModelRequirement::Optional => None,
            CachedModelRequirement::Required => anyhow::bail!(
                "no cached models for provider '{provider}'. Run /refresh-models in the TUI, or pass a cached provider/model with --model"
            ),
        }
    };
    draft.take_unnamed_auth(reference_provider, provider, profile.auth_id());
    if let Some(model) = model {
        draft.replace_model(model);
    }
    Ok(())
}

fn apply_model_override(
    config: &Config,
    draft: &mut CliDraft,
    reference: &str,
    cli_provider: Option<&str>,
    store: &dyn CredentialStore,
) -> anyhow::Result<()> {
    let model_override = effective_model_override(config, reference, cli_provider)?;
    let qualified = match model_override.provider.as_deref() {
        Some(provider) => Some((provider, model_override.model.as_str())),
        None => split_model_reference(&model_override.model),
    };
    let selection = match qualified {
        Some((provider, model)) => {
            // The catalog still checks the inferred auth against the model's
            // own auth modes. An explicit `--auth` is applied afterward and
            // still takes precedence.
            let auth = inferred_auth(provider, Some(model), draft.named_auth(), store)
                .map(|profile| profile.auth_id().to_string());
            catalog::resolve_model_selection_for_provider(
                provider,
                model,
                catalog::SelectionAuthContext {
                    current: auth.as_deref(),
                    available: auth.as_slice(),
                },
            )?
        }
        None => {
            // The catalog takes an empty current provider and auth for none.
            let (current_provider, current_auth) =
                (draft.provider().unwrap_or(""), draft.auth().unwrap_or(""));
            catalog::resolve_model_selection_for_auths(
                &model_override.model,
                current_provider,
                current_auth,
                &[current_auth.to_owned()],
            )?
        }
    };
    let reference = qualified.map_or_else(|| selection.provider.clone(), |(name, _)| name.into());
    draft.take_unnamed_auth(&reference, &selection.provider, &selection.auth);
    draft.set_model(selection.model, model_override.alias);
    Ok(())
}

/// Auth the CLI selects for `provider` when `--auth` is omitted, shared by
/// `--provider`, `--model provider/model`, and the startup model refresh.
///
/// A legacy alias such as `xai-oauth` keeps its pinned auth. Otherwise, in
/// order: `named`, the auth config names, when the provider offers it and it
/// has credentials; the one a new conversation on `model` would run on; the
/// named keyed auth without credentials, so a keyed host never drops to
/// keyless (which `--save` would persist); the provider default. `None` for an
/// unknown provider. Only this provider's modes are checked, so the store is
/// not queried for every provider.
fn inferred_auth(
    provider: &str,
    model: Option<&str>,
    named: Option<&str>,
    store: &dyn CredentialStore,
) -> Option<provider::ResolvedProviderProfile> {
    let profile = provider::resolve_provider_reference(provider).ok()?;
    if provider::legacy_provider_alias(provider).is_some() {
        return Some(profile);
    }
    let descriptor = profile.provider;
    let keyed = |mode: &provider::AuthMode| !matches!(mode.auth_kind, ProviderAuthKind::None);
    let available = provider_auths_with_credentials(descriptor.name, store);
    let named = named
        .and_then(|named| descriptor.auth_mode(named))
        .filter(keyed);
    let current = named.map(|mode| mode.id);
    let settled = match model {
        Some(model) => unchosen_auth(descriptor.name, model, current, &available),
        None => Some(provider_auth_with_credentials(
            descriptor, current, &available,
        )),
    }
    .and_then(|auth| descriptor.auth_mode(auth))
    .filter(|mode| keyed(mode) && available.iter().any(|auth| auth == mode.id));
    let auth = settled
        .or(named)
        .unwrap_or_else(|| descriptor.default_auth());
    Some(provider::ResolvedProviderProfile {
        provider: descriptor,
        auth,
    })
}

fn effective_model_override(
    config: &Config,
    reference: &str,
    cli_provider: Option<&str>,
) -> anyhow::Result<ResolvedModelReference> {
    // Resolve once before refresh or catalog validation so both paths act on
    // the same concrete target.
    let mut resolved = config
        .model_aliases
        .resolve(reference)
        .map_err(|error| anyhow::anyhow!("--model: {error}"))?;
    match (cli_provider, resolved.provider.as_deref(), &resolved.alias) {
        (Some(pinned), Some(alias_provider), Some(_)) if pinned != alias_provider => {
            anyhow::bail!(
                "model alias '{reference}' resolves to provider '{alias_provider}', which conflicts with --provider {pinned}"
            );
        }
        _ => {}
    }
    resolved.provider = resolved
        .provider
        .or_else(|| cli_provider.map(str::to_string));
    Ok(resolved)
}

async fn refresh_model_list_for_provider(
    provider: &str,
    auth: &str,
    selected_model: Option<&str>,
    explicit_selection: bool,
    store: &dyn credentials::CredentialStore,
    endpoint: ProviderModelEndpoint<'_>,
) -> anyhow::Result<bool> {
    let Some(descriptor) = provider::provider_descriptor(provider) else {
        return Ok(false);
    };
    let needs_model_discovery = needs_model_discovery(descriptor, selected_model);
    let needs_capabilities = selected_model
        .is_some_and(|model| provider_model_capabilities_need_refresh(provider, model));
    if !descriptor.supports_model_refresh() || (!needs_model_discovery && !needs_capabilities) {
        return Ok(false);
    }
    match refresh_provider_models_with_store(provider, auth, store, endpoint).await {
        Ok(_) => Ok(true),
        Err(error)
            if explicit_selection
                && needs_model_discovery
                && provider_requires_cached_models(provider) =>
        {
            Err(error.into())
        }
        Err(_) => Ok(true),
    }
}

fn selected_model_for_refresh(config: &Config, provider: &str) -> Option<String> {
    match &config.conversation_model {
        Some(chosen) if chosen.provider == provider => Some(chosen.model.clone()),
        _ => catalog::default_model_for_provider(provider),
    }
}

/// Whether startup must fetch `descriptor`'s model list before it can select.
///
/// A descriptor default makes `default_model_for_provider` answer even on an
/// empty cache, so a named model is checked on its own: selection accepts the
/// descriptor default uncached, and any other model must be listed. Only a
/// missing or stale list (24h) is refetched for it; a fresh list that lacks
/// the model (a typo or retired id) fails fast instead of waiting on the
/// network every run.
fn needs_model_discovery(
    descriptor: &provider::ProviderDescriptor,
    selected_model: Option<&str>,
) -> bool {
    let requires_cache = descriptor.model_source == ProviderModelSource::CachedProviderModels;
    let selected_uncached = requires_cache
        && !provider_models_are_fresh(descriptor.name)
        && selected_model.is_some_and(|model| {
            descriptor.default_model != Some(model)
                && cached_provider_model(descriptor.name, model).is_none()
        });
    selected_uncached
        || (catalog::default_model_for_provider(descriptor.name).is_none()
            && (selected_model.is_none() || requires_cache))
}

fn provider_requires_cached_models(provider: &str) -> bool {
    provider::provider_descriptor(provider)
        .map(|descriptor| descriptor.model_source == ProviderModelSource::CachedProviderModels)
        .unwrap_or(false)
}

/// Splits a `provider/model` reference at its first `/`, the way the catalog
/// resolver does. `None` for a bare model id or an empty side.
fn split_model_reference(reference: &str) -> Option<(&str, &str)> {
    let (provider, model) = reference.trim().split_once('/')?;
    let (provider, model) = (provider.trim(), model.trim());
    (!provider.is_empty() && !model.is_empty()).then_some((provider, model))
}

#[cfg(test)]
#[path = "cli_config_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "cli_config_refresh_tests.rs"]
mod refresh_tests;

#[cfg(test)]
#[path = "cli_config_custom_hosts_tests.rs"]
mod custom_hosts_tests;
