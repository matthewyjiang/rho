use pretty_assertions::assert_eq;

use super::*;
use crate::model::{
    models_dev::{
        with_models_dev_cache_dir_for_tests, write_cached_model_metadata_for_tests, ModelMetadata,
    },
    provider_models::{
        replace_cached_provider_models_for_tests, with_provider_models_cache_dir_for_tests,
        ProviderModel,
    },
    ReasoningCapabilities,
};

/// Runs `f` against empty models.dev and provider-model caches.
fn with_empty_caches<T>(f: impl FnOnce() -> T) -> T {
    let catalog = tempfile::tempdir().unwrap();
    let provider = tempfile::tempdir().unwrap();
    with_models_dev_cache_dir_for_tests(catalog.path().to_path_buf(), || {
        with_provider_models_cache_dir_for_tests(provider.path().to_path_buf(), || {
            // Names resolve once per process; isolate each case on enter and drop.
            let _names = ModelDisplayNameCacheGuard::new();
            f()
        })
    })
}

fn named_metadata(display_name: &str) -> ModelMetadata {
    ModelMetadata {
        display_name: Some(display_name.to_string()),
        reasoning_metadata_complete: true,
        ..ModelMetadata::default()
    }
}

fn provider_model(model: &str, display_name: &str) -> ProviderModel {
    ProviderModel {
        provider: "anthropic".into(),
        model: model.into(),
        display_name: display_name.into(),
        context_window: None,
        max_output_tokens: None,
        reasoning_capabilities: ReasoningCapabilities::Unknown,
    }
}

/// Covers: a name that lands mid-session must reach the next text that names
/// the model. Pinning the first miss for the process would strand the startup
/// prefetch, which cannot beat the system prompt to the first lookup.
/// Owner: pure unit
#[test]
fn a_catalog_write_reaches_a_lookup_that_already_missed() {
    let writers: [(&str, fn()); 2] = [
        ("models.dev row", || {
            write_cached_model_metadata_for_tests(
                "anthropic",
                "claude-fable-5",
                &named_metadata("Claude Fable 5"),
            );
        }),
        ("provider model list", || {
            replace_cached_provider_models_for_tests(
                "anthropic",
                &[provider_model("claude-fable-5", "Claude Fable 5")],
            )
            .unwrap();
        }),
    ];

    for (writer, write) in writers {
        with_empty_caches(|| {
            assert_eq!(
                model_display_name("anthropic", "claude-fable-5"),
                None,
                "{writer}: no name before the write"
            );

            write();

            assert_eq!(
                model_display_name("anthropic", "claude-fable-5").as_deref(),
                Some("Claude Fable 5"),
                "{writer}: name after the write"
            );
        });
    }
}

// Covers: parallel catalog fixtures must not share cached names or misses.
// Owner: display-name cache namespace; no scheduling race is needed to reproduce it.
#[test]
fn fixture_catalogs_do_not_share_cached_names() {
    let _names = ModelDisplayNameCacheGuard::new();
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    for (directory, name) in [(&first, "First catalog"), (&second, "Second catalog")] {
        with_models_dev_cache_dir_for_tests(directory.path().to_path_buf(), || {
            write_cached_model_metadata_for_tests(
                "anthropic",
                "fixture-isolated-model",
                &named_metadata(name),
            );
        });
    }
    for (directory, name) in [(&first, "First catalog"), (&second, "Second catalog")] {
        with_models_dev_cache_dir_for_tests(directory.path().to_path_buf(), || {
            assert_eq!(
                model_display_name("anthropic", "fixture-isolated-model").as_deref(),
                Some(name),
            );
        });
    }
}

#[test]
fn prefers_the_catalog_name_then_the_provider_name_then_nothing() {
    struct Case {
        name: &'static str,
        catalog: Option<ModelMetadata>,
        provider_models: Vec<ProviderModel>,
        expected_name: Option<&'static str>,
        expected_reference: &'static str,
    }

    let cases = [
        Case {
            name: "catalog name wins over the provider name",
            catalog: Some(named_metadata("Claude Fable 5")),
            provider_models: vec![provider_model("claude-fable-5", "Claude Fable 5 (latest)")],
            expected_name: Some("Claude Fable 5"),
            expected_reference: "anthropic/claude-fable-5 (Claude Fable 5)",
        },
        Case {
            name: "provider name fills in when the catalog has none",
            catalog: None,
            provider_models: vec![provider_model("claude-fable-5", "Claude Fable 5")],
            expected_name: Some("Claude Fable 5"),
            expected_reference: "anthropic/claude-fable-5 (Claude Fable 5)",
        },
        Case {
            name: "a provider name equal to the id is not a name",
            catalog: None,
            provider_models: vec![provider_model("claude-fable-5", "claude-fable-5")],
            expected_name: None,
            expected_reference: "anthropic/claude-fable-5",
        },
        Case {
            name: "an unknown model shows its id alone",
            catalog: None,
            provider_models: Vec::new(),
            expected_name: None,
            expected_reference: "anthropic/claude-fable-5",
        },
    ];

    for case in cases {
        with_empty_caches(|| {
            if let Some(metadata) = &case.catalog {
                write_cached_model_metadata_for_tests("anthropic", "claude-fable-5", metadata);
            }
            replace_cached_provider_models_for_tests("anthropic", &case.provider_models).unwrap();

            assert_eq!(
                model_display_name("anthropic", "claude-fable-5").as_deref(),
                case.expected_name,
                "{}",
                case.name
            );
            assert_eq!(
                model_reference_with_display_name("anthropic", "claude-fable-5"),
                case.expected_reference,
                "{}",
                case.name
            );
        });
    }
}

// Covers: ensure must not hit the network when a full catalog snapshot is already
// current on disk. Interactive startup awaits ensure before permanent prompt text.
// Owner: pure unit
#[tokio::test]
async fn ensure_is_a_no_op_when_the_catalog_snapshot_is_current() {
    use models_dev::mark_catalog_snapshot_current_for_tests;

    let _lock = crate::provider::custom_provider_registry_test_lock();
    crate::provider::reset_custom_openai_compatible_providers_for_tests();
    let catalog = tempfile::tempdir().unwrap();
    let provider = tempfile::tempdir().unwrap();
    let written = with_models_dev_cache_dir_for_tests(catalog.path().to_path_buf(), || {
        with_provider_models_cache_dir_for_tests(provider.path().to_path_buf(), || {
            let _names = ModelDisplayNameCacheGuard::new();
            write_cached_model_metadata_for_tests(
                "anthropic",
                "claude-fable-5",
                &named_metadata("Claude Fable 5"),
            );
            mark_catalog_snapshot_current_for_tests();
            futures_util::future::FutureExt::now_or_never(ensure_model_catalog_names())
        })
    });
    assert_eq!(
        written,
        Some(0),
        "ensure must finish without awaiting the network when the snapshot is current"
    );
    crate::provider::reset_custom_openai_compatible_providers_for_tests();
}

// Covers: a same-version snapshot that is older than the freshness window must
// not permanently suppress hydrate. Later launches need new or completed rows
// without a binary cache-version bump.
// Owner: pure unit
#[tokio::test]
async fn ensure_awaits_when_the_catalog_snapshot_is_stale() {
    use models_dev::age_catalog_snapshot_for_tests;

    let _lock = crate::provider::custom_provider_registry_test_lock();
    crate::provider::reset_custom_openai_compatible_providers_for_tests();
    let catalog = tempfile::tempdir().unwrap();
    let provider = tempfile::tempdir().unwrap();
    let pending = with_models_dev_cache_dir_for_tests(catalog.path().to_path_buf(), || {
        with_provider_models_cache_dir_for_tests(provider.path().to_path_buf(), || {
            let _names = ModelDisplayNameCacheGuard::new();
            write_cached_model_metadata_for_tests(
                "anthropic",
                "claude-fable-5",
                &named_metadata("Claude Fable 5"),
            );
            // Same version as this binary, but updated_at is past the window.
            age_catalog_snapshot_for_tests();
            futures_util::future::FutureExt::now_or_never(ensure_model_catalog_names())
        })
    });
    assert_eq!(
        pending, None,
        "a stale same-version snapshot must not short-circuit ensure"
    );
    crate::provider::reset_custom_openai_compatible_providers_for_tests();
}

/// Covers: a name two models from one provider share does not name either
/// on its own, so text that shows one model keeps its id; a name only one
/// model carries still does.
/// Owner: pure unit
#[test]
fn a_shared_name_names_neither_model_on_its_own() {
    with_empty_caches(|| {
        replace_cached_provider_models_for_tests(
            "anthropic",
            &[
                provider_model("claude-sol", "Claude Sol"),
                provider_model("claude-sol-pro", "Claude Sol"),
                provider_model("claude-fable-5", "Claude Fable 5"),
            ],
        )
        .unwrap();

        assert_eq!(
            ["claude-sol", "claude-sol-pro", "claude-fable-5"]
                .map(|model| unambiguous_model_display_name("anthropic", model)),
            [None, None, Some("Claude Fable 5".to_string())]
        );
    });
}

// Covers: a cached miss must expire on discovery without naming a legacy host's model.
// Owner: model display name cache
#[test]
fn cliproxyapi_display_names_follow_the_discovered_endpoint() {
    use crate::provider::{
        custom_provider_registry_test_lock, CliProxyApi, CustomProviderThreadScope,
        OpenAiCompatibleApi,
    };
    let _lock = custom_provider_registry_test_lock();
    with_empty_caches(|| {
        let name = CliProxyApi::NAME;
        let model = "team/alias";
        let profile = CliProxyApi {
            base_url: &"https://example.test/a".parse().unwrap(),
            api: OpenAiCompatibleApi::Responses,
        };
        let scope =
            CustomProviderThreadScope::enter(profile.intern_with(std::iter::empty()).unwrap());
        assert_eq!(model_display_name(name, model), None);
        replace_cached_provider_models_for_tests(
            provider_models::cache_key(name),
            &[provider_model(model, "Team model")],
        )
        .unwrap();
        assert_eq!(
            model_display_name(name, model).as_deref(),
            Some("Team model")
        );
        drop(scope);
        assert_eq!(model_display_name(name, model), None);
        let other = CliProxyApi {
            base_url: &"https://example.test/b".parse().unwrap(),
            ..profile
        };
        other.install_with(std::iter::empty()).unwrap();
        let in_flight = memoized(Answers::Names, name, model, |provider, id| {
            profile.install_with(std::iter::empty()).unwrap();
            read_model_display_name(provider, id)
        });
        let scope =
            CustomProviderThreadScope::enter(other.intern_with(std::iter::empty()).unwrap());
        let after_switch = model_display_name(name, model);
        drop(scope);
        crate::provider::reset_custom_openai_compatible_providers_for_tests();
        assert_eq!(in_flight.as_deref(), Some("Team model"));
        assert_eq!(after_switch, None);
    });
}
