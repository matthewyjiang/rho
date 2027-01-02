use super::{config_error, fields};
use rho_protocol::{
    ProviderEntry, ProviderOffer, RpcError, SetupField, SetupInput, SetupKey, SetupKeyScope,
    SetupKind, SetupMethod, SetupPurpose,
};
use rho_providers::{
    auth::login_dispatch::ProviderAuthentication,
    credentials::CredentialStore,
    model::catalog,
    provider::{
        self, AuthMode, CliProxyApi, CliProxyApiKey, OpenAiCompatibleApi, ProviderAuthKind,
        ProviderDescriptor,
    },
};
use rho_sessions::{
    app::credential_writes,
    config::{Config, ProxySetup},
    credential_store::{self, StoreSelection},
};
use sha2::{Digest, Sha256};

const CREATE: &str = "+openai-compatible";
const PROXY: &str = "+cliproxyapi";

/// The entries a setup screen shows before the rest, in this order.
const POPULAR: [&str; 4] = ["anthropic", "openai", "xai", "meta"];

/// What a method sets up, as its ID names it.
#[derive(Clone, Copy)]
pub(super) enum Target {
    Create,
    Proxy,
    SignIn(&'static ProviderDescriptor, AuthMode),
}

impl Target {
    pub fn parse(id: &str) -> Option<Self> {
        match id {
            CREATE => Some(Self::Create),
            PROXY => Some(Self::Proxy),
            _ => {
                let (name, auth) = id.split_once(':')?;
                let descriptor = provider::provider_descriptor(name)?;
                let mode = descriptor
                    .auth_mode(auth)
                    .filter(|mode| !matches!(mode.auth_kind, ProviderAuthKind::None))?;
                Some(Self::SignIn(descriptor, mode))
            }
        }
    }
}

pub(super) struct Catalog<'a> {
    pub config: &'a Config,
    pub store: &'a dyn CredentialStore,
    pub selection: StoreSelection,
}

impl Catalog<'_> {
    /// Every entry: [`POPULAR`] in its order, then the rest by name.
    pub fn entries(&self) -> Result<Vec<ProviderEntry>, RpcError> {
        let mut entries = Vec::new();
        for group in catalog::login_groups() {
            let mut methods = Vec::new();
            let mut purpose = SetupPurpose::Decision;
            for login in &group.methods {
                let (descriptor, mode) = provider::resolve_auth_mode(&login.target.auth)
                    .ok_or_else(|| config_error("an offered sign-in is unknown"))?;
                if descriptor.serves_chat() {
                    purpose = SetupPurpose::Conversation;
                }
                if descriptor.name != CliProxyApi::NAME || self.config.providers.proxy().is_none() {
                    let later = !super::offer(mode.auth_kind).leads;
                    methods.push((later, self.sign_in(descriptor, mode)));
                }
            }
            methods.sort_by_key(|(later, _)| *later);
            let methods = methods.into_iter().map(|(_, method)| method).collect();
            let offer = ProviderOffer::new(purpose, methods);
            entries.push(ProviderEntry::new(group.id, group.prompt, offer));
        }
        if let Some(method) = self.proxy()? {
            let offer = ProviderOffer::new(SetupPurpose::Conversation, vec![method]);
            if let Some(entry) = entries
                .iter_mut()
                .find(|entry| entry.id == CliProxyApi::NAME)
            {
                entry.setup = offer;
            } else {
                entries.push(ProviderEntry::new(CliProxyApi::NAME, "CLIProxyAPI", offer));
            }
        }
        let offer = ProviderOffer::new(SetupPurpose::Conversation, vec![self.create()]);
        entries.push(ProviderEntry::new(CREATE, "Custom server", offer));
        for entry in &mut entries {
            entry.popular = POPULAR.contains(&entry.id.as_str());
        }
        entries.sort_by_cached_key(|entry| {
            let popular = POPULAR.iter().position(|id| *id == entry.id);
            (
                popular.unwrap_or(POPULAR.len()),
                entry.name.to_lowercase(),
                entry.id.clone(),
            )
        });
        Ok(entries)
    }

    /// One method as it is offered now, reading no other provider's key.
    pub fn method(&self, target: Target) -> Result<Option<SetupMethod>, RpcError> {
        Ok(match target {
            Target::Create => Some(self.create()),
            Target::Proxy => self.proxy()?,
            Target::SignIn(descriptor, mode) => Some(self.sign_in(descriptor, mode)),
        })
    }

    /// Completes `method`: where its key goes, and the revision that changes
    /// with anything it shows.
    fn offered(&self, mut method: SetupMethod) -> SetupMethod {
        method.store = method.key().map(|key| {
            credential_store::wire::status(
                self.selection,
                (key.state == SetupKey::Unavailable).then(|| "Couldn't save keys".into()),
            )
        });
        let shown = serde_json::to_vec(&method).expect("a setup method serializes");
        method.revision = hex::encode(Sha256::digest(shown));
        method
    }

    fn create(&self) -> SetupMethod {
        let mut address = fields::address("http://127.0.0.1:8000/v1");
        address.help = Some("Include /v1 if your server uses it.".into());
        let fields = vec![
            SetupField::new("name", "Name", SetupInput::text(None)),
            address,
            fields::format(OpenAiCompatibleApi::ChatCompletions),
            fields::key(
                SetupKey::None,
                SetupKeyScope::Server,
                CREATE,
                "Custom server",
                /*optional*/ true,
            ),
        ];
        self.offered(SetupMethod::new(
            CREATE,
            "Add custom server",
            SetupKind::Form,
            fields,
        ))
    }

    /// `None` when a custom server has taken the name.
    fn proxy(&self) -> Result<Option<SetupMethod>, RpcError> {
        let Some(setup) = ProxySetup::start(&self.config.providers).map_err(config_error)? else {
            return Ok(None);
        };
        let state = match setup.destination().key_source(self.store) {
            Ok(CliProxyApiKey::Environment) => SetupKey::Environment,
            Ok(CliProxyApiKey::Stored) => SetupKey::Stored,
            Ok(CliProxyApiKey::Keyless) => SetupKey::None,
            Err(error) => unreadable(error),
        };
        let edit = self.config.providers.proxy().is_some();
        let mut address = fields::address(setup.base());
        if !edit {
            address.help = Some("Use the API address (usually /v1), not the dashboard.".into());
        }
        let mut key = fields::key(
            state,
            SetupKeyScope::Address,
            PROXY,
            "CLIProxyAPI",
            /*optional*/ true,
        );
        key.help = Some("Use an API key, not the management key.".into());
        let mut method = SetupMethod::new(
            PROXY,
            "API proxy server",
            SetupKind::Form,
            vec![address, fields::format(setup.api()), key],
        );
        method.provider = Some(CliProxyApi::NAME.into());
        method.edit = edit;
        Ok(Some(self.offered(method)))
    }

    fn sign_in(&self, descriptor: &ProviderDescriptor, mode: AuthMode) -> SetupMethod {
        let name = descriptor.name;
        let label = catalog::named_login_method_prompt(mode.id)
            .unwrap_or(super::offer(mode.auth_kind).label);
        let mut method = SetupMethod::new(
            format!("{name}:{}", mode.id),
            label,
            SetupKind::Login,
            Vec::new(),
        );
        method.provider = Some(name.into());
        method.auth = Some(mode.id.into());
        if descriptor.enabled_by_config_table() {
            let (region, profile) = self.config.providers.bedrock_login().unwrap_or_default();
            if matches!(mode.auth_kind, ProviderAuthKind::AwsCli { .. }) {
                let mut field = SetupField::new(
                    "profile",
                    "Profile (optional)",
                    SetupInput::text(profile.map(String::from)),
                );
                field.required = false;
                field.help = Some("Leave blank to use AWS_PROFILE or your default profile.".into());
                method.fields.push(field);
            }
            let default = region
                .map(String::from)
                .or_else(|| self.store.environment_variable("AWS_REGION"))
                .or_else(|| self.store.environment_variable("AWS_DEFAULT_REGION"))
                .unwrap_or_else(|| "us-east-1".into());
            method.fields.push(SetupField::new(
                "region",
                "Region",
                SetupInput::region(default),
            ));
        }
        match mode.auth_kind {
            ProviderAuthKind::ApiKey { .. } => {
                method.kind = SetupKind::Form;
                let custom = self.config.providers.custom.get(name);
                if let Some(base) = self
                    .config
                    .resolved_provider_endpoint(name)
                    .filter(|_| descriptor.collects_login_endpoint() || custom.is_some())
                {
                    method.fields.push(fields::address(base.as_str()));
                }
                if let Some(host) = custom {
                    method.fields.push(fields::format(host.api));
                    method.label = format!("Edit {name}");
                    method.edit = true;
                }
                method.fields.push(self.key(descriptor, mode));
            }
            ProviderAuthKind::Command { .. } => {
                method.kind = SetupKind::Form;
                method.help = Some(
                    "Runs your configured sign-in command. Check your config before continuing."
                        .into(),
                );
            }
            _ => {}
        }
        self.offered(method)
    }

    fn key(&self, descriptor: &ProviderDescriptor, mode: AuthMode) -> SetupField {
        let environment = credential_writes::environment_override(mode.id, |name| {
            self.store.environment_variable(name)
        });
        let state = match environment {
            Some(_) => SetupKey::Environment,
            None => match credential_writes::saved_api_key(mode.id, self.store) {
                Ok(Some(_)) => SetupKey::Stored,
                Ok(None) => SetupKey::None,
                Err(error) => unreadable(error),
            },
        };
        let mut field = fields::key(
            state,
            SetupKeyScope::Server,
            descriptor.name,
            descriptor.display_name,
            descriptor.has_none_auth(),
        );
        if state == SetupKey::None {
            if let Ok(Some(source)) =
                ProviderAuthentication::reusable_api_key_source(self.store, mode.id)
            {
                field.required = false;
                field.help = Some(format!("Leave blank to use your {}.", source.login_label));
            }
        }
        field
    }
}

fn unreadable(error: impl std::fmt::Display) -> SetupKey {
    tracing::warn!("could not read a saved API key for setup: {error:#}");
    SetupKey::Unavailable
}
