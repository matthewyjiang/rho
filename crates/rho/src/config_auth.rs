//! Whether the conversation model's auth was chosen or filled in, and the
//! auth a session on it starts on.
//!
//! An auth someone chose (`model.auth` in `config.toml`, `--auth`, an
//! agent's pin) is the one a session starts on, signed in or not, so a
//! client asks to sign in to it. An auth nothing chose is only the
//! provider's default; every starting point settles it instead. A new
//! conversation, a draft too, takes a signed-in account before an API key
//! ([`ConversationModel::settle_inferred_auth`]); a reopened session or a
//! fork keeps the account it ran on
//! ([`ConversationModel::keep_inferred_auth`]); an agent keeps its parent's
//! ([`ConversationModel::settle_parents_auth`]).

use rho_providers::{
    credentials::{auth_has_credentials, CredentialStore},
    model::catalog::SelectionAuthContext,
    provider::{self, ProviderDescriptor},
};

use super::{AuthSource, Config, ConversationModel, ProviderConfigs};

/// Where [`ConversationModel::auth`] came from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum AuthOrigin {
    /// Someone chose it: a session starts on it even without credentials.
    Configured,
    /// Filled in because nothing chose one: the provider's default, until
    /// a session settles it on the auth with credentials.
    #[default]
    Inferred,
}

impl ConversationModel {
    /// The auth `config.toml` keeps: the chosen one, or none when it was
    /// filled in, so a write never pins an auth nobody chose.
    pub(crate) fn configured_auth(&self) -> Option<String> {
        match self.auth_origin {
            AuthOrigin::Configured => Some(self.auth.clone()),
            AuthOrigin::Inferred => None,
        }
    }

    /// Runs on `auth`, chosen, which sessions start on as it is.
    pub(crate) fn choose_auth(&mut self, auth: impl Into<String>) {
        self.auth = auth.into();
        self.auth_origin = AuthOrigin::Configured;
    }

    /// Runs on `auth`, filled in for want of a choice.
    pub(crate) fn infer_auth(&mut self, auth: impl Into<String>) {
        self.auth = auth.into();
        self.auth_origin = AuthOrigin::Inferred;
    }

    /// Moves an inferred auth to the one a new conversation starts on with
    /// `available`, the auths that have credentials (see
    /// [`unchosen_auth`]). A chosen auth stays.
    pub(crate) fn settle_inferred_auth(&mut self, available: &[String]) {
        self.settle_from(/*ran_on*/ None, available);
    }

    /// [`Self::settle_inferred_auth`] for a conversation that already ran on
    /// `ran_on`: it keeps that account while it has credentials. The auth
    /// stays inferred, so it still moves once they are gone.
    pub(crate) fn keep_inferred_auth(&mut self, ran_on: &str, available: &[String]) {
        self.settle_from(Some(ran_on), available);
    }

    fn settle_from(&mut self, ran_on: Option<&str>, available: &[String]) {
        if self.auth_origin == AuthOrigin::Inferred {
            if let Some(auth) = unchosen_auth(&self.provider, &self.model, ran_on, available) {
                self.auth = auth.into();
            }
        }
    }

    /// Settles the auth an agent that names a model but no auth took from
    /// its parent: the parent's account, unless the rule for a new
    /// conversation picks another auth for this model than for the ones the
    /// provider lists, as the account may not serve it.
    pub(crate) fn settle_parents_auth(&mut self, available: &[String]) {
        let fresh = unchosen_auth(&self.provider, &self.model, /*ran_on*/ None, available);
        let usual = provider::provider_descriptor(&self.provider).map(|descriptor| {
            provider_auth_with_credentials(descriptor, /*preferred_auth*/ None, available)
        });
        let parents = self.auth.clone();
        self.settle_from((fresh == usual).then_some(parents.as_str()), available);
    }
}

/// The auth that sends the key `store` holds for `provider`, when `auth` is
/// a custom host's keyless one. `None` keeps `auth`: a host that needs no
/// key has none stored.
pub(crate) fn stored_key_over_keyless(
    provider: &str,
    auth: &str,
    store: &dyn CredentialStore,
) -> Option<&'static str> {
    if auth != provider::KEYLESS_AUTH {
        return None;
    }
    let selected = provider::interned_custom_provider(provider)?
        .discovery_auth(store)
        .id;
    (selected != provider::KEYLESS_AUTH).then_some(selected)
}

/// The auth an internal agent's run on `provider`'s `model` uses, for an
/// `auth` that comes from `origin`: a chosen one as it is, a filled-in one
/// as a new conversation signed in with `store` settles it. Even a chosen
/// `none` gives way to a custom host's stored key, as it does for the
/// conversation at startup: older versions saved a `none` nobody chose.
/// `providers` are the run's own: a CLIProxyAPI key belongs to one endpoint,
/// and the process may have another active.
pub(crate) fn auth_to_run(
    providers: &ProviderConfigs,
    provider: &str,
    model: &str,
    auth: &str,
    origin: AuthOrigin,
    store: &dyn CredentialStore,
) -> String {
    // Hosts that cannot be interned fail the provider's build, which says why.
    let _scope = providers.thread_scope();
    if let Some(keyed) = stored_key_over_keyless(provider, auth, store) {
        return keyed.to_owned();
    }
    if origin == AuthOrigin::Configured {
        return auth.to_owned();
    }
    let available = provider_auths_with_credentials(provider, store);
    unchosen_auth(provider, model, /*ran_on*/ None, &available)
        .unwrap_or(auth)
        .to_owned()
}

/// An auth `config.toml` names, and the provider it names it for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct NamedAuth {
    provider: String,
    auth: String,
}

impl Config {
    /// The auth someone chose for `provider`, which wins over any rule: the
    /// conversation model's when it is on `provider`, else the file's.
    pub(crate) fn named_auth(&self, provider: &str) -> Option<&str> {
        match &self.conversation_model {
            Some(chosen) if chosen.provider == provider => {
                (chosen.auth_origin == AuthOrigin::Configured).then_some(&chosen.auth)
            }
            _ => self
                .file_auth
                .as_ref()
                .filter(|named| named.provider == provider)
                .map(|named| &named.auth),
        }
        .map(String::as_str)
    }

    /// Notes the auth the file just loaded names, before a session or its
    /// agent replaces the conversation model.
    pub(crate) fn record_file_auth(&mut self) {
        self.file_auth = self
            .conversation_model
            .as_ref()
            .filter(|chosen| chosen.auth_origin == AuthOrigin::Configured)
            .map(|chosen| NamedAuth {
                provider: chosen.provider.clone(),
                auth: chosen.auth.clone(),
            });
    }
}

/// The auth `provider` runs on when nothing chose one: its default, or
/// keyless for a provider rho does not describe, such as a custom host,
/// whose stored key loading promotes it to.
pub(crate) fn provider_default_auth(provider: &str) -> String {
    provider::provider_descriptor(provider).map_or_else(
        || provider::KEYLESS_AUTH.into(),
        |descriptor| descriptor.default_auth().id.into(),
    )
}

/// The auth of an internal agent on `provider` whose entry names none, and
/// where it came from: the conversation model's when it is on the same
/// provider, else the provider's default, else, for a provider rho does not
/// describe, the conversation model's.
pub(crate) fn filled_in_auth(
    provider: &str,
    current: Option<&ConversationModel>,
) -> (String, AuthSource) {
    let on_provider = current.filter(|current| current.provider == provider);
    let auth = match (on_provider, provider::provider_descriptor(provider)) {
        (Some(current), _) => current.auth.clone(),
        (None, Some(descriptor)) => descriptor.default_auth().id.into(),
        (None, None) => current
            .map(|current| current.auth.clone())
            .unwrap_or_default(),
    };
    let chosen = on_provider.is_some_and(|current| current.auth_origin == AuthOrigin::Configured);
    let source = if chosen {
        AuthSource::Conversation
    } else {
        AuthSource::Provider
    };
    (auth, source)
}

/// The auth a conversation on `provider`'s `model` runs on when nobody chose
/// one, of `available`, the auths that have credentials: `ran_on`, the one it
/// already runs on, if any, else as [`SelectionAuthContext`] ranks them; the
/// provider's default when none is available. `None` for a provider rho does
/// not describe.
pub(crate) fn unchosen_auth(
    provider: &str,
    model: &str,
    ran_on: Option<&str>,
    available: &[String],
) -> Option<&'static str> {
    let descriptor = provider::provider_descriptor(provider)?;
    let selected = SelectionAuthContext {
        current: ran_on,
        available,
    }
    .select_for_model(provider, model);
    descriptor.auth_mode(&selected).map(|mode| mode.id)
}

/// The auth of `descriptor`'s that fetches its model lists or answers a
/// decision model, for which no conversation model counts: `preferred_auth`
/// when it is in `available_auths`, else the one new conversations run on.
pub(crate) fn provider_auth_with_credentials(
    descriptor: &'static ProviderDescriptor,
    preferred_auth: Option<&str>,
    available_auths: &[String],
) -> &'static str {
    let modes: Vec<String> = descriptor
        .auth_modes()
        .map(|mode| mode.id.to_string())
        .collect();
    let selected = SelectionAuthContext {
        current: preferred_auth,
        available: available_auths,
    }
    .select(&modes);
    descriptor
        .auth_mode(&selected)
        .unwrap_or_else(|| descriptor.default_auth())
        .id
}

/// The auth modes of `provider` that `store` has credentials for. Only
/// that provider's are read, so the store is not asked for every provider.
pub(crate) fn provider_auths_with_credentials(
    provider: &str,
    store: &dyn CredentialStore,
) -> Vec<String> {
    provider::provider_descriptor(provider)
        .into_iter()
        .flat_map(|descriptor| descriptor.auth_modes())
        .filter(|mode| auth_has_credentials(store, mode.id).unwrap_or(false))
        .map(|mode| mode.id.to_string())
        .collect()
}

#[cfg(test)]
#[path = "config_auth_tests.rs"]
mod tests;
