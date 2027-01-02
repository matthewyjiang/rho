//! Resolve only a server-offered method. Neither a caller-supplied provider ID nor
//! a value in the public field map can select a credential account.
use super::{
    offers::{Catalog, CREATE, PROXY},
    pinned_store,
};
use rho_protocol::{
    ProviderSetupParams as Params, ProviderSetupResponse as Response, SetupInput, SetupKind,
    SetupMethod, StoreSelectedBy,
};
use rho_providers::{
    auth::login_dispatch::ProviderAuthentication,
    credentials::{CredentialResult, CredentialStore, CredentialStoreBackend},
    provider::{self, CliProxyApi, ProviderAuthKind, KEYLESS_AUTH},
};
use rho_sessions::{
    app::credential_writes,
    config::{Config, ProviderConfigs, ProxySetup},
    credential_store::StoreSelection,
};
use std::sync::Arc;

pub(super) fn invalid(field: &str, message: &str) -> Response {
    Response::Invalid {
        field: Some(field.into()),
        message: message.into(),
    }
}
pub(super) fn conflict() -> Response {
    Response::Invalid {
        field: None,
        message: "Settings changed elsewhere. Reopen to review before saving.".into(),
    }
}
pub(super) fn failed() -> Response {
    Response::Invalid {
        field: None,
        message: "Couldn't save settings. Check your choices and try again.".into(),
    }
}
const ADDRESS: &str = "Enter a full http:// or https:// address.";
const REGION: &str = "Enter a valid AWS region, such as us-east-1.";

pub(in crate::app::daemon_host) struct Draft {
    pub config: Config,
    pub original: ProviderConfigs,
    pub selection: StoreSelection,
    pub credentials: Arc<dyn CredentialStore>,
    pub provider: String,
    pub auth: String,
    pub kind: SetupKind,
    pub account: Option<&'static str>,
    pub previous_key: Option<String>,
    /// The key to save: the typed one, or a sibling sign-in's that also works
    /// here. Blank removes the saved one.
    pub new_key: Option<String>,
}

impl Draft {
    pub fn read(
        mut config: Config,
        params: &Params,
        daemon: Option<CredentialStoreBackend>,
    ) -> Result<Self, Response> {
        let (selection, credentials) =
            pinned_store(&config, &params.environment, daemon).map_err(|_| failed())?;
        let _scope = config.providers.thread_scope().map_err(|_| failed())?;
        let method = Catalog {
            config: &config,
            selection,
            store: credentials.as_ref(),
        }
        .entries()
        .map_err(|_| failed())?
        .into_iter()
        .filter_map(|entry| entry.setup)
        .flat_map(|offer| offer.methods)
        .find(|m| m.target == params.method)
        .ok_or_else(conflict)?;
        validate(&method, params)?;
        let original = config.providers.clone();
        let provider = apply(&mut config, &method, params)?;
        let _scope = config.providers.thread_scope().map_err(|_| failed())?;
        let descriptor = provider::provider_descriptor(&provider).ok_or_else(conflict)?;
        let mode = if let Some(auth) = &method.auth {
            descriptor.auth_mode(auth)
        } else {
            descriptor
                .auth_modes()
                .find(|mode| matches!(mode.auth_kind, ProviderAuthKind::ApiKey { .. }))
        }
        .ok_or_else(conflict)?;
        let mut draft = Self {
            config,
            original,
            selection,
            credentials,
            provider,
            auth: mode.id.into(),
            kind: method.kind,
            account: None,
            previous_key: None,
            new_key: params.key.clone(),
        };
        if let ProviderAuthKind::ApiKey { account, .. } = mode.auth_kind {
            let store = draft.credentials.as_ref();
            let env = credential_writes::environment_override(mode.id, |name| {
                store.environment_variable(name)
            })
            .is_some();
            let changed = method.fields.iter().any(|f| f.id == "address")
                && method.target.id != PROXY
                && method
                    .target
                    .saved
                    .get("address")
                    .and_then(|url| url::Url::parse(url).ok())
                    .zip(draft.config.resolved_provider_endpoint(&draft.provider))
                    .is_some_and(|(old, new)| {
                        old.host() != new.host()
                            || old.port_or_known_default() != new.port_or_known_default()
                    });
            if method.target.id == PROXY && params.key.as_deref() == Some("") {
                return Err(invalid("key", "Leave blank to keep the saved key."));
            }
            if env && changed {
                return Err(invalid("address", "Can't change address while an environment key is set. Clear it first, or add a new server."));
            }
            if env && (params.key.is_some() || method.target.id == CREATE) {
                return Err(invalid(
                    "key",
                    "Set by an environment variable; can't be changed here.",
                ));
            }
            if !env {
                draft.previous_key =
                    credential_writes::saved_api_key(mode.id, store).map_err(|_| failed())?;
                if changed && draft.previous_key.is_some() && params.key.is_none() {
                    return Err(invalid("key", "New host or port: saved key won't be sent. Leave blank to remove it, or enter a new key."));
                }
                if method.target.id == CREATE
                    && draft.previous_key.is_some()
                    && params.key.is_none()
                {
                    return Err(invalid("key", "That address already has a saved key. Remove the old key or add a new server."));
                }
                if params
                    .key
                    .as_deref()
                    .is_some_and(|key| !key.is_empty() && key.trim().is_empty())
                {
                    return Err(invalid("key", "Enter an API key."));
                }
                if params.key.is_none() && draft.previous_key.is_none() {
                    draft.new_key = shared_key(store, mode.id).map_err(|_| failed())?;
                }
                let effective = draft.new_key.as_ref().or(draft.previous_key.as_ref());
                if effective.is_none_or(String::is_empty) {
                    if !descriptor.has_none_auth() {
                        return Err(invalid("key", "Enter an API key."));
                    }
                    draft.auth = KEYLESS_AUTH.into();
                }
                if draft.new_key.is_some()
                    && (draft.previous_key.is_some() || effective.is_some_and(|k| !k.is_empty()))
                {
                    // A shared key is in the store already, so that one is chosen.
                    if params.key.is_some()
                        && method
                            .target
                            .store
                            .as_ref()
                            .is_none_or(|s| s.selected_by == StoreSelectedBy::Default)
                    {
                        return Err(failed());
                    }
                    draft.account = Some(account);
                }
            }
        }
        Ok(draft)
    }
}

/// The saved key of a sign-in that shares its keys with `auth`, as OpenCode's
/// two plans do.
fn shared_key(store: &dyn CredentialStore, auth: &str) -> CredentialResult<Option<String>> {
    match ProviderAuthentication::reusable_api_key_source(store, auth)? {
        Some(source) => ProviderAuthentication::shared_api_key(store, source, auth),
        None => Ok(None),
    }
}

fn validate(method: &SetupMethod, params: &Params) -> Result<(), Response> {
    if params.values.keys().any(|id| {
        !method
            .fields
            .iter()
            .any(|f| &f.id == id && !matches!(f.input, SetupInput::Key { .. }))
    }) || (params.key.is_some()
        && !method
            .fields
            .iter()
            .any(|f| matches!(f.input, SetupInput::Key { .. })))
    {
        return Err(conflict());
    }
    for field in &method.fields {
        if matches!(field.input, SetupInput::Key { .. }) {
            continue;
        }
        let value = params.values.get(&field.id).map_or("", |v| v.trim());
        if field.required && value.is_empty() {
            return Err(invalid(&field.id, "This field is required."));
        }
        if matches!(&field.input, SetupInput::Choice { options, .. } if !options.iter().any(|option| option.value == value))
        {
            return Err(invalid(&field.id, "Choose one of the listed options."));
        }
    }
    Ok(())
}

fn apply(config: &mut Config, method: &SetupMethod, params: &Params) -> Result<String, Response> {
    let value = |id: &str| params.values.get(id).map_or("", |v| v.trim());
    let name = method.provider.as_deref().unwrap_or_else(|| value("name"));
    let providers = &mut config.providers;
    if method.target.id == PROXY {
        let mut setup = ProxySetup::start(providers)
            .map_err(|_| conflict())?
            .ok_or_else(conflict)?;
        setup
            .set_base(value("address"))
            .map_err(|_| invalid("address", ADDRESS))?;
        setup.set_api(value("api")).map_err(|_| conflict())?;
        setup.apply(providers).map_err(|_| conflict())?;
    } else if params.values.contains_key("api") {
        if method.target.id == CREATE {
            if name == CliProxyApi::NAME || providers.custom.contains_key(name) {
                return Err(conflict());
            }
            if provider::builtin_providers()
                .iter()
                .any(|known| known.name == name)
            {
                return Err(invalid(
                    "name",
                    "Rho already uses that name. Choose another.",
                ));
            }
            provider::validate_custom_provider_name(name).map_err(|_| {
                invalid(
                    "name",
                    "Start with a lowercase letter; use only a-z, 0-9 or -.",
                )
            })?;
        }
        providers
            .set_custom_endpoint(
                name,
                value("address"),
                value("api").parse().map_err(|_| conflict())?,
            )
            .map_err(|_| invalid("address", ADDRESS))?;
    } else if params.values.contains_key("address") {
        providers
            .set_endpoint(name, value("address"))
            .map_err(|_| invalid("address", ADDRESS))?;
    } else if params.values.contains_key("region") {
        if method.kind == SetupKind::Login {
            let profile = value("profile");
            if profile.starts_with('-') {
                return Err(invalid("profile", "Profile name can't start with -."));
            }
            providers
                .set_bedrock_aws_login((!profile.is_empty()).then_some(profile), value("region"))
                .map_err(|_| invalid("region", REGION))?;
        } else {
            providers
                .set_bedrock_region(value("region"))
                .map_err(|_| invalid("region", REGION))?;
        }
    }
    Ok(name.into())
}
