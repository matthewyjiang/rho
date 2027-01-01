use rho_protocol::{ModelListKind, ModelListRefresh, ModelRefreshOutcome};
use rho_providers::{
    model::catalog::{default_model_for_provider, LoginTarget},
    provider::{provider_descriptor, ProviderModelSource},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::tui) enum LoginModel {
    Listed(String),
    Choose,
    Ambiguous,
    Empty,
    Missing,
}

pub(in crate::tui) fn after_login(
    target: &LoginTarget,
    lists: &[ModelListRefresh],
    available: &[String],
) -> LoginModel {
    let Some(provider) = provider_descriptor(&target.provider) else {
        return LoginModel::Missing;
    };
    if provider.model_source == ProviderModelSource::StaticCatalog {
        return LoginModel::Choose;
    }
    // A failed refresh leaves the previous account's rows on disk.
    let chat = lists
        .iter()
        .find(|list| list.provider == target.provider && list.list == ModelListKind::Chat);
    match chat.map(|list| &list.outcome) {
        Some(ModelRefreshOutcome::Refreshed { models: 0 }) => return LoginModel::Empty,
        Some(ModelRefreshOutcome::Refreshed { .. }) => {}
        _ => return LoginModel::Missing,
    }
    // The daemon can have listed on a different active profile. Its report
    // names the provider but not which of those profiles it used.
    if provider.auth_modes().any(|mode| {
        mode.id != rho_providers::provider::KEYLESS_AUTH
            && mode.id != target.auth
            && available.iter().any(|auth| auth == mode.id)
    }) {
        return LoginModel::Ambiguous;
    }
    match default_model_for_provider(&target.provider) {
        Some(model) if provider.default_model == Some(model.as_str()) => LoginModel::Listed(model),
        Some(_) => LoginModel::Choose,
        None => LoginModel::Missing,
    }
}

#[cfg(test)]
#[path = "selection_tests.rs"]
mod tests;
