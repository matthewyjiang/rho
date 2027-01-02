use std::sync::Arc;

use tracing::Instrument;

use rho_sessions::app::agent_binding::settlement::ProviderRefreshStatus;

#[path = "cli_config_draft.rs"]
mod draft;
use draft::CliDraft;
pub(super) use draft::ProviderWithoutModel;
use {
    crate::cli::{Cli, Command, TriggersCommand},
    rho_providers::credentials::{self, CredentialStore},
    rho_providers::model::{
        catalog,
        provider_models::{
            cached_provider_model, forget_provider_models,
            provider_model_capabilities_need_refresh, provider_models_are_fresh,
            refresh_provider_models_with_store, ProviderModelEndpoint,
        },
    },
    rho_providers::provider::{self, ProviderAuthKind, ProviderModelSource},
    rho_sessions::config::{
        provider_auth_with_credentials, provider_auths_with_credentials, unchosen_auth, Config,
        ConversationModel, ProviderConfigs,
    },
    rho_sessions::model_aliases::ResolvedModelReference,
};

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
        anyhow::bail!("--agent is not supported with rho bot open: the bot is its own agent");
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
    if let Some(Command::Acp(crate::cli::AcpArgs { t3code: true, .. })) = &cli.command {
        anyhow::bail!("--t3code was removed in Rho 4.0; set T3 Code's Rho arguments to acp");
    }
    // `rho acp` sessions run in the rho daemon under its config (#1670);
    // the host picks the model and mode per session.
    if let (Some(Command::Acp(_)), Some(flag)) = (&cli.command, config_flags(cli).first()) {
        anyhow::bail!(
            "rho acp does not take {flag}: its sessions run in the rho daemon, under its own config; choose the model and mode in the ACP host"
        );
    }
    if let Some(Command::Triggers { command, .. }) = &cli.command {
        let mut refused = session_flags(cli);
        if matches!(command, Some(TriggersCommand::Add { .. })) {
            // It is `add`'s own too, which clap gives it from either place.
            refused.retain(|flag| *flag != "--agent");
        }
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
    let reference = provider;
    let provider = provider::legacy_provider_alias(reference).map_or(reference, |(name, _)| name);
    let explicit_selection = cli.provider.is_some() || cli.model.is_some() || cli.auth.is_some();
    // A host not logged in is never probed: naming it fails with the login
    // hint, and a saved selection is reported unavailable when it builds.
    if let Err(error) = config.providers.require_endpoint_login(provider) {
        if explicit_selection {
            return Err(error.into());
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
    let auth = match cli.auth.as_deref() {
        Some(auth) => auth.to_string(),
        // Probe with the auth the overrides will select, so a keyed host is
        // not probed anonymously.
        None => {
            let configured = config
                .conversation_model
                .as_ref()
                .map(|chosen| &chosen.auth);
            inferred_auth(
                reference,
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
    // A saved model needs no default discovery. Keep this separate from
    // automation's decision to wait for an explicitly requested custom model.
    let selected_model = selected_model.as_deref().or_else(|| {
        config
            .conversation_model
            .as_ref()
            .filter(|chosen| chosen.provider == provider)
            .map(|chosen| chosen.model.as_str())
    });
    let attempted =
        refresh_model_list_for_provider(provider, &auth, selected_model, store, model_endpoint)
            .await?;
    Ok(if attempted {
        ProviderRefreshStatus::Attempted {
            provider: provider.to_string(),
        }
    } else {
        ProviderRefreshStatus::NotAttempted
    })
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
    /// An explicit id, or the configured model when no provider was named.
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
        .or_else(|| {
            config
                .conversation_model
                .as_ref()
                .filter(|chosen| {
                    cli.provider.is_none() && Some(chosen.provider.as_str()) == provider
                })
                .map(|chosen| chosen.model.clone())
        });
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
    /// `rho run`: fail so the user refreshes or names a model.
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
            if cli.model.is_some() {
                ProviderOverride::WithModel
            } else {
                ProviderOverride::Bare
            },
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
                if cli.model.is_some() {
                    ProviderOverride::WithModel
                } else {
                    ProviderOverride::AuthOnly
                },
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

#[derive(Debug)]
pub(super) struct ModelChoices {
    pub(super) provider: &'static provider::ProviderDescriptor,
    pub(super) models: Vec<String>,
}

impl std::fmt::Display for ModelChoices {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let examples = self.models[..self.models.len().min(3)].join(", ");
        write!(
            f,
            "{} needs a model; add --model MODEL, such as {examples}",
            self.provider.name
        )
    }
}

impl std::error::Error for ModelChoices {}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ProviderOverride {
    WithModel,
    Bare,
    AuthOnly,
}

fn apply_provider_override(
    draft: &mut CliDraft,
    provider: &str,
    selection: ProviderOverride,
    store: &dyn CredentialStore,
    cached_models: CachedModelRequirement,
) -> anyhow::Result<()> {
    let reference_provider = provider;
    let profile = inferred_auth(provider, /*model*/ None, draft.named_auth(), store)
        .ok_or_else(|| anyhow::anyhow!("unknown provider '{provider}' for --provider"))?;
    let provider = profile.provider_name();
    rho_sessions::config::ensure_serves_chat(provider)?;
    let model = if selection == ProviderOverride::WithModel
        || (selection == ProviderOverride::Bare && draft.provider() == Some(provider))
    {
        None
    } else if let Some(model) = catalog::default_model_for_provider(provider).filter(|_| {
        profile.provider.model_source == ProviderModelSource::StaticCatalog
            || provider_models_are_fresh(provider)
    }) {
        // The catalog also uses its first row for ordering. Only a listed
        // preference on a discovered provider is a launch choice.
        if selection == ProviderOverride::Bare
            && cached_models == CachedModelRequirement::Required
            && (profile.provider.model_source == ProviderModelSource::StaticCatalog
                || profile.provider.default_model != Some(model.as_str()))
        {
            let models: Vec<_> =
                catalog::available_models_for_auths(&[profile.auth_id().to_owned()])
                    .into_iter()
                    .filter(|entry| entry.provider == provider)
                    .map(|entry| entry.model)
                    // Both --model and the saved config interpret a leading @ as an alias.
                    .filter(|id| !id.starts_with('@') && !id.contains(char::is_control))
                    .collect();
            anyhow::ensure!(
                !models.is_empty(),
                "{provider} lists no usable model names; choose another provider"
            );
            return Err(ModelChoices {
                provider: profile.provider,
                models,
            }
            .into());
        }
        Some(model)
    } else {
        match cached_models {
            CachedModelRequirement::Optional => None,
            CachedModelRequirement::Required => {
                anyhow::bail!("provider lists no models; add --model MODEL to choose one")
            }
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
            let profile = inferred_auth(provider, Some(model), draft.named_auth(), store);
            let auth = profile.map(|profile| profile.auth_id().to_string());
            let context = catalog::SelectionAuthContext {
                current: auth.as_deref(),
                available: auth.as_slice(),
            };
            let resolved = catalog::resolve_model_selection_for_provider(provider, model, context);
            match (resolved, profile) {
                (Err(catalog::ModelSelectionError::UnavailableModel { .. }), Some(profile))
                    if model_override.alias.is_none()
                        && profile.provider.model_source
                            == ProviderModelSource::CachedProviderModels
                        && !has_usable_list(profile.provider_name()) =>
                {
                    // A key can serve a model without permission to list it.
                    catalog::ModelSelection {
                        provider: profile.provider_name().to_owned(),
                        model: profile.provider.canonicalize_model_id(model),
                        auth: profile.auth_id().to_owned(),
                        from_catalog: false,
                    }
                }
                (result, _) => result?,
            }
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
        Err(error) if needs_model_discovery => anyhow::bail!(
            "could not load models: {}; add --model MODEL to choose one",
            rho_sessions::app::model_refresh::failure(&error)
        ),
        Err(_) => Ok(true),
    }
}

fn has_usable_list(provider: &str) -> bool {
    provider_models_are_fresh(provider) && catalog::default_model_for_provider(provider).is_some()
}

/// A provider-only choice needs a fresh, nonempty list. A literal model
/// can run without listing permission, but a fresh list catches typos.
fn needs_model_discovery(
    descriptor: &provider::ProviderDescriptor,
    selected_model: Option<&str>,
) -> bool {
    selected_model.is_none()
        && descriptor.model_source == ProviderModelSource::CachedProviderModels
        && !has_usable_list(descriptor.name)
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
