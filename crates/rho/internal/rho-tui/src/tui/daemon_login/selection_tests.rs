use super::*;
use rho_providers::model::{
    catalog::login_target_for_auth,
    provider_models::{
        replace_cached_aliased_provider_models_for_tests, with_provider_models_cache_dir_for_tests,
    },
};

// Covers: a signed-out login must not silently use a shipped, stale or arbitrary row.
// Owner: post-login model selection
#[test]
fn only_a_listed_preference_can_switch_a_signed_out_session() {
    let static_login = login_target_for_auth("codex").unwrap();
    assert_eq!(after_login(&static_login, &[], &[]), LoginModel::Choose);
    let target = login_target_for_auth("mistral-api-key").unwrap();
    let cache = tempfile::tempdir().unwrap();
    with_provider_models_cache_dir_for_tests(cache.path().into(), || {
        let choose = |outcome| {
            let list = ModelListRefresh {
                provider: target.provider.clone(),
                list: ModelListKind::Chat,
                outcome,
            };
            after_login(&target, &[list], &[])
        };
        let loaded = ModelRefreshOutcome::Refreshed { models: 1 };
        replace_cached_aliased_provider_models_for_tests(
            "mistral",
            &[("medium", "Medium", &["mistral-medium-latest"])],
        )
        .unwrap();
        assert_eq!(after_login(&target, &[], &[]), LoginModel::Missing);
        assert_eq!(
            choose(ModelRefreshOutcome::Failed {
                message: "offline".into()
            }),
            LoginModel::Missing
        );
        assert_eq!(
            choose(ModelRefreshOutcome::Refreshed { models: 0 }),
            LoginModel::Empty
        );
        assert_eq!(
            choose(loaded.clone()),
            LoginModel::Listed("mistral-medium-latest".into())
        );
        replace_cached_aliased_provider_models_for_tests("mistral", &[("other", "Other", &[])])
            .unwrap();
        assert_eq!(choose(loaded), LoginModel::Choose);
    });
}
