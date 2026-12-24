//! The login records providers keep in their `[providers.<name>]` table:
//! Ollama's endpoint and Bedrock's AWS profile and region. Every login path
//! writes one and every logout removes it.

use super::{bedrock::BedrockConfig, ProviderConfigs, ProviderEndpointConfig};

/// A login record `[providers.<name>]` holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum LoginRecord {
    /// An Ollama endpoint or a custom host.
    Host(ProviderEndpointConfig),
    /// Bedrock's AWS profile and region.
    Bedrock(BedrockConfig),
}

impl ProviderConfigs {
    /// The login record of `provider`: its host, or Bedrock's table.
    pub(crate) fn login_record(&self, provider: &str) -> Option<LoginRecord> {
        if rho_providers::provider::provider_descriptor(provider)
            .is_some_and(|descriptor| descriptor.enabled_by_config_table())
        {
            return self.aws_bedrock.clone().map(LoginRecord::Bedrock);
        }
        self.host(provider).cloned().map(LoginRecord::Host)
    }

    /// Replaces the login record of `provider`; `None` removes it.
    pub(crate) fn set_login_record(&mut self, provider: &str, record: Option<LoginRecord>) {
        match record {
            Some(LoginRecord::Bedrock(bedrock)) => self.aws_bedrock = Some(bedrock),
            Some(LoginRecord::Host(endpoint)) => self.set_host(provider, Some(endpoint)),
            None if rho_providers::provider::provider_descriptor(provider)
                .is_some_and(|descriptor| descriptor.enabled_by_config_table()) =>
            {
                self.aws_bedrock = None;
            }
            None => self.set_host(provider, None),
        }
    }

    /// Whether auth profile `auth` stores nothing and counts as signed in
    /// only once its provider's table records the login: an AWS login
    /// before `/login aws-bedrock`, or after `/logout`.
    pub(crate) fn awaits_config_login(&self, auth: &str) -> bool {
        rho_providers::provider::resolve_auth_mode(auth).is_some_and(|(descriptor, mode)| {
            matches!(
                mode.auth_kind,
                rho_providers::provider::ProviderAuthKind::AwsCli { .. }
            ) && self.awaits_endpoint_login(*descriptor)
        })
    }

    /// A built-in host whose `/login` collects an endpoint (Ollama) and that
    /// is not logged in.
    ///
    /// For such a host `[providers.<name>]` is the login record, with or
    /// without a key: every login path writes it ([`Self::record_login`]) and
    /// `/logout` removes it ([`Self::forget_login`]). Until then the host is
    /// neither refreshed nor listed; its keyless profile needs no credentials,
    /// so credential availability alone would probe any local server.
    ///
    /// A provider turned on by its config table (Bedrock) waits the same way
    /// until `[providers.<name>]` exists, so no AWS endpoint is contacted for
    /// anyone who has not asked for it.
    pub(crate) fn awaits_endpoint_login(
        &self,
        descriptor: rho_providers::provider::ProviderDescriptor,
    ) -> bool {
        if descriptor.enabled_by_config_table() {
            return self.aws_bedrock.is_none();
        }
        descriptor.collects_login_endpoint() && self.endpoint(descriptor.name).is_none()
    }

    /// Refuses a session on `provider` while it awaits its endpoint login, as
    /// a missing credential, so startup offers `/login` and ACP answers
    /// `auth_required` instead of probing a server the user never set up.
    pub(crate) fn require_endpoint_login(
        &self,
        provider: &str,
    ) -> Result<(), rho_providers::model::ModelError> {
        match rho_providers::provider::provider_descriptor(provider) {
            Some(descriptor) if self.awaits_endpoint_login(*descriptor) => {
                Err(rho_providers::model::ModelError::missing_credentials(
                    if descriptor.enabled_by_config_table() {
                        "AWS Bedrock is not set up; run /login aws-bedrock in the TUI"
                    } else {
                        "not logged in to Ollama; run /login ollama in the TUI"
                    },
                ))
            }
            _ => Ok(()),
        }
    }

    /// Records a login to `descriptor` when it is a host logged in through its
    /// endpoint and none is recorded yet, at its default API base. Logins that
    /// collect no URL (`rho login`, ACP sign-in) call this. Returns whether
    /// anything changed.
    ///
    /// Bedrock gets an empty table, which turns it on with the region and
    /// profile the AWS environment selects; `/login aws-bedrock` records
    /// both itself.
    pub(crate) fn record_login(
        &mut self,
        descriptor: rho_providers::provider::ProviderDescriptor,
    ) -> anyhow::Result<bool> {
        if !self.awaits_endpoint_login(descriptor) {
            return Ok(false);
        }
        if descriptor.enabled_by_config_table() {
            self.aws_bedrock = Some(BedrockConfig::default());
            return Ok(true);
        }
        let rho_providers::provider::ProviderRuntime::OpenAiCompatible {
            default_api_base, ..
        } = descriptor.runtime
        else {
            anyhow::bail!("{} has no default API base to log in to", descriptor.name);
        };
        self.set_endpoint(descriptor.name, default_api_base)?;
        Ok(true)
    }

    /// Removes the login record of a host logged in through its endpoint.
    /// Returns whether one was recorded.
    pub(crate) fn forget_login(
        &mut self,
        descriptor: rho_providers::provider::ProviderDescriptor,
    ) -> bool {
        if descriptor.enabled_by_config_table() {
            return self.aws_bedrock.take().is_some();
        }
        descriptor.collects_login_endpoint() && self.ollama.take().is_some()
    }
}
