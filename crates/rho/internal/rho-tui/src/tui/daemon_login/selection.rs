use rho_protocol::{ModelListKind, ModelListRefresh, ModelRefreshOutcome};
use rho_providers::{
    model::catalog::{default_model_for_provider, LoginTarget},
    provider::{provider_descriptor, ProviderModelSource},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::tui) enum LoginModel {
    Listed(String),
    Choose,
    Missing,
}

pub(super) fn after_login(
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
    // A failed refresh leaves the previous account's rows on disk. A successful
    // one can be for another active profile: the daemon lists on its preferred auth.
    if !lists.iter().any(|list| {
        list.provider == target.provider
            && list.list == ModelListKind::Chat
            && matches!(list.outcome, ModelRefreshOutcome::Refreshed { models: 1.. })
    }) {
        return LoginModel::Missing;
    }
    if provider
        .auth_modes()
        .any(|mode| mode.id != target.auth && available.iter().any(|auth| auth == mode.id))
    {
        return LoginModel::Choose;
    }
    default_model_for_provider(&target.provider).map_or(LoginModel::Missing, LoginModel::Listed)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Covers: a signed-out login must not silently use a shipped or stale row.
    // Owner: post-login model selection
    #[test]
    fn static_models_need_a_choice_and_failed_logins_ignore_the_previous_list() {
        let mut target = LoginTarget {
            provider: "openai-codex".into(),
            auth: "codex".into(),
            label: String::new(),
        };
        assert_eq!(after_login(&target, &[], &[]), LoginModel::Choose);
        target.provider = "openai".into();
        target.auth = "api-key".into();
        let cache = tempfile::tempdir().unwrap();
        use rho_providers::model::provider_models::{
            replace_cached_provider_models_for_tests, with_provider_models_cache_dir_for_tests,
            ProviderModel,
        };
        with_provider_models_cache_dir_for_tests(cache.path().into(), || {
            replace_cached_provider_models_for_tests(
                "openai",
                &[ProviderModel {
                    provider: "openai".into(),
                    model: "previous".into(),
                    display_name: "Previous".into(),
                    context_window: None,
                    max_output_tokens: None,
                    reasoning_capabilities: Default::default(),
                }],
            )
            .unwrap();
            assert_eq!(after_login(&target, &[], &[]), LoginModel::Missing);
            for (outcome, expected) in [
                (
                    ModelRefreshOutcome::Failed {
                        message: "offline".into(),
                    },
                    LoginModel::Missing,
                ),
                (
                    ModelRefreshOutcome::Refreshed { models: 0 },
                    LoginModel::Missing,
                ),
                (
                    ModelRefreshOutcome::Refreshed { models: 1 },
                    LoginModel::Listed("previous".into()),
                ),
            ] {
                let list = ModelListRefresh {
                    provider: "openai".into(),
                    list: ModelListKind::Chat,
                    outcome,
                };
                assert_eq!(after_login(&target, &[list], &[]), expected);
            }
        });
    }
}
