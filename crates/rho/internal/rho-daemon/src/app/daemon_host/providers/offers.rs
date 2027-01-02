use super::{config_error, fields};
use rho_protocol::{
    ProviderEntry, ProviderOffer, RpcError, SetupField, SetupInput, SetupKey, SetupKind,
    SetupMethod, SetupPurpose, SetupTarget,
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
use std::collections::BTreeSet;

pub(super) const CREATE: &str = "+openai-compatible";
pub(super) const PROXY: &str = "+cliproxyapi";
const ADDRESS_HELP: &str = "Include /v1 if your server uses it.";

pub(super) struct Catalog<'a> {
    pub config: &'a Config,
    pub store: &'a dyn CredentialStore,
    pub selection: StoreSelection,
}

impl Catalog<'_> {
    pub fn entries(&self) -> Result<Vec<ProviderEntry>, RpcError> {
        let mut entries = Vec::new();
        let mut grouped = BTreeSet::new();
        for group in catalog::login_groups() {
            let mut methods = Vec::new();
            let mut purpose = SetupPurpose::Decision;
            for login in &group.methods {
                let (descriptor, mode) =
                    provider::resolve_auth_mode(&login.target.auth).ok_or_else(config_error)?;
                grouped.insert(descriptor.name);
                if descriptor.serves_chat() {
                    purpose = SetupPurpose::Conversation;
                }
                if descriptor.name == CliProxyApi::NAME && self.config.providers.proxy().is_some() {
                    continue;
                }
                methods.push((
                    !super::offer(mode.auth_kind).leads,
                    self.method(descriptor, mode),
                ));
            }
            methods.sort_by_key(|(later, _)| *later);
            let mut entry = super::entry(&group)
                .unwrap_or_else(|| ProviderEntry::new(group.id, group.prompt, vec![]));
            entry.setup = Some(ProviderOffer::new(
                purpose,
                methods.into_iter().map(|(_, method)| method).collect(),
            ));
            entries.push(entry);
        }
        // A purely keyless descriptor has no credential group at all.
        for descriptor in provider::providers()
            .into_iter()
            .filter(|d| !grouped.contains(d.name))
        {
            let purpose = if descriptor.serves_chat() {
                SetupPurpose::Conversation
            } else {
                SetupPurpose::Decision
            };
            let methods = descriptor
                .auth_modes()
                .map(|mode| self.method(descriptor, mode))
                .collect();
            let mut entry = ProviderEntry::new(descriptor.name, descriptor.display_name, vec![]);
            entry.setup = Some(ProviderOffer::new(purpose, methods));
            entries.push(entry);
        }
        if let Some(setup) =
            ProxySetup::start(&self.config.providers).map_err(|_| config_error())?
        {
            let offer = ProviderOffer::new(SetupPurpose::Conversation, vec![self.proxy(&setup)]);
            if let Some(entry) = entries
                .iter_mut()
                .find(|entry| entry.id == CliProxyApi::NAME)
            {
                entry.setup = Some(offer);
            } else {
                let mut entry = ProviderEntry::new(CliProxyApi::NAME, "CLIProxyAPI", vec![]);
                entry.setup = Some(offer);
                entries.push(entry);
            }
        }
        let mut entry = ProviderEntry::new(CREATE, "Custom server", vec![]);
        let target = self.target(CREATE, SetupKey::None);
        let fields = vec![
            SetupField::new("name", "Name", SetupInput::Text { default: None }),
            fields::address("http://127.0.0.1:8000/v1", ADDRESS_HELP),
            fields::format(OpenAiCompatibleApi::ChatCompletions),
            fields::key(&target, CREATE, "Custom server", /*optional*/ true),
        ];
        entry.setup = Some(ProviderOffer::new(
            SetupPurpose::Conversation,
            vec![SetupMethod::new(
                target,
                "Add custom server",
                SetupKind::Form,
                fields,
            )],
        ));
        entries.push(entry);
        super::sort(&mut entries);
        Ok(entries)
    }

    fn target(&self, id: &str, key: SetupKey) -> SetupTarget {
        let mut target = SetupTarget::new(id);
        target.key = key;
        target.store = Some(credential_store::wire::status(
            self.selection,
            (key == SetupKey::Unavailable).then(|| "Couldn't save keys".into()),
        ));
        target
    }

    fn proxy(&self, setup: &ProxySetup) -> SetupMethod {
        let key = match setup.destination().key_source(self.store) {
            Ok(CliProxyApiKey::Environment) => SetupKey::Environment,
            Ok(CliProxyApiKey::Stored) => SetupKey::Stored,
            Ok(CliProxyApiKey::Keyless) => SetupKey::None,
            Err(_) => SetupKey::Unavailable,
        };
        let mut target = self.target(PROXY, key);
        if self.config.providers.proxy().is_some() {
            target.saved.insert("address".into(), setup.base().into());
            target
                .saved
                .insert("api".into(), setup.api().as_str().into());
        }
        let mut field = fields::key(&target, PROXY, "CLIProxyAPI", /*optional*/ true);
        field.help = Some("Use an API key, not the management key.".into());
        let fields = vec![
            fields::address(
                setup.base(),
                "Use the API address (usually /v1), not the dashboard.",
            ),
            fields::format(setup.api()),
            field,
        ];
        let mut method = SetupMethod::new(target, "API proxy server", SetupKind::Form, fields);
        method.provider = Some(CliProxyApi::NAME.into());
        method
    }

    fn method(&self, descriptor: &ProviderDescriptor, mode: AuthMode) -> SetupMethod {
        let name = descriptor.name;
        let label = catalog::named_login_method_prompt(mode.id)
            .unwrap_or(super::offer(mode.auth_kind).label);
        let auth = mode.id;
        let mut target = SetupTarget::new(format!("{name}:{auth}"));
        let mut fields = Vec::new();
        let mut kind = SetupKind::Login;
        let mut label = label.to_owned();
        if let Some(base) = self.config.resolved_provider_endpoint(name) {
            target.saved.insert("address".into(), base.to_string());
        }
        if descriptor.enabled_by_config_table() {
            let (region, profile) = self.config.providers.bedrock_login().unwrap_or_default();
            if let Some(region) = region {
                target.saved.insert("region".into(), region.into());
            }
            if let Some(profile) = profile {
                target.saved.insert("profile".into(), profile.into());
            }
            if matches!(mode.auth_kind, ProviderAuthKind::AwsCli { .. }) {
                let mut field = SetupField::new(
                    "profile",
                    "Profile (optional)",
                    SetupInput::Text {
                        default: profile.map(String::from),
                    },
                );
                field.required = false;
                field.help = Some("Leave blank to use AWS_PROFILE or your default profile.".into());
                fields.push(field);
            }
            let default = region
                .map(String::from)
                .or_else(|| self.store.environment_variable("AWS_REGION"))
                .or_else(|| self.store.environment_variable("AWS_DEFAULT_REGION"))
                .unwrap_or_else(|| "us-east-1".into());
            fields.push(SetupField::new(
                "region",
                "Region",
                SetupInput::Region {
                    default: Some(default),
                },
            ));
        }
        match mode.auth_kind {
            ProviderAuthKind::ApiKey { .. } => {
                kind = SetupKind::Form;
                let key = if credential_writes::environment_override(mode.id, |var| {
                    self.store.environment_variable(var)
                })
                .is_some()
                {
                    SetupKey::Environment
                } else {
                    match credential_writes::saved_api_key(mode.id, self.store) {
                        Ok(Some(_)) => SetupKey::Stored,
                        Ok(None) => SetupKey::None,
                        Err(_) => SetupKey::Unavailable,
                    }
                };
                let saved = target.saved;
                target = self.target(&target.id, key);
                target.saved = saved;
                let custom = self.config.providers.custom.get(name);
                if descriptor.collects_login_endpoint() || custom.is_some() {
                    fields.push(fields::address(&target.saved["address"], ADDRESS_HELP));
                    if let Some(host) = custom {
                        target.saved.insert("api".into(), host.api.as_str().into());
                        fields.push(fields::format(host.api));
                        label = format!("Edit {name}");
                    }
                }
                let optional = descriptor
                    .auth_modes()
                    .any(|mode| matches!(mode.auth_kind, ProviderAuthKind::None));
                let mut field = fields::key(&target, name, descriptor.display_name, optional);
                if key == SetupKey::None {
                    if let Ok(Some(source)) =
                        ProviderAuthentication::reusable_api_key_source(self.store, mode.id)
                    {
                        field.required = false;
                        field.help =
                            Some(format!("Leave blank to use your {}.", source.login_label));
                    }
                }
                fields.push(field);
            }
            ProviderAuthKind::Command { .. } => {
                kind = SetupKind::Form;
                label =
                    "Runs your configured sign-in command. Check your config before continuing."
                        .into();
            }
            ProviderAuthKind::None => kind = SetupKind::Form,
            _ => {}
        }
        let mut method = SetupMethod::new(target, label, kind, fields);
        method.provider = Some(name.into());
        method.auth = Some(mode.id.into());
        method
    }
}
