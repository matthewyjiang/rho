use super::*;
use crate::model::{
    provider_models::{
        replace_cached_provider_models_for_tests, with_provider_models_cache_dir_for_tests,
        ProviderModel,
    },
    ReasoningLevelSet,
};
use pretty_assertions::assert_eq;
use serde_json::{json, Value};

// Covers: history must not initialize or migrate caches to estimate prices.
// Owner: read-only models.dev lookup.
#[test]
fn history_prices_leave_missing_and_incompatible_caches_alone() {
    let dir = tempfile::tempdir().unwrap();
    with_models_dev_cache_dir_for_tests(dir.path().to_owned(), || {
        let path = models_dev_sqlite_path();
        assert!(CachedPrices::open().is_none());
        assert!(!path.exists());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        Connection::open(&path)
            .unwrap()
            .execute_batch("CREATE TABLE unrelated(id)")
            .unwrap();
        let before = std::fs::read(&path).unwrap();
        assert!(CachedPrices::open().is_none());
        assert_eq!(std::fs::read(&path).unwrap(), before);
        let writer = Connection::open(&path).unwrap();
        writer
            .execute_batch("CREATE TABLE model_metadata(id); BEGIN EXCLUSIVE")
            .unwrap();
        assert!(CachedPrices::open().is_none());
    });
}

// Covers: usage through a proxy of the user's own counted as unpriced, though
// the catalog has the model its id names; and a bare id taking a guess.
// Owner: read-only models.dev lookup.
#[test]
fn history_prices_a_proxied_model_by_the_maker_in_its_id() {
    let dir = tempfile::tempdir().unwrap();
    with_models_dev_cache_dir_for_tests(dir.path().to_owned(), || {
        let metadata = ModelMetadata {
            cost_default: Some(ModelCost {
                input_micros_per_m: Some(4_000_000),
                ..Default::default()
            }),
            ..Default::default()
        };
        for model in ["maker/fixture", "maker/partial"] {
            write_cached_upstream_model_metadata(MODEL_ID_CATALOG_CACHE_PROVIDER, model, &metadata);
        }
        // Where hydration puts a row without usable reasoning controls.
        Connection::open(models_dev_sqlite_path())
            .unwrap()
            .execute(
                "UPDATE model_metadata SET provider = ?1 WHERE model = 'maker/partial'",
                [cliproxyapi::PARTIAL_ROWS],
            )
            .unwrap();
        let prices = CachedPrices::open().unwrap();
        let cost = |model| {
            prices
                .lookup("proxy", model)
                .and_then(|row| row.cost_default)
        };
        assert_eq!(cost("maker/fixture"), metadata.cost_default);
        assert_eq!(cost("maker/partial"), metadata.cost_default);
        assert_eq!(cost("fixture"), None);
    });
}

fn catalog(api: &Value) -> super::document::ModelsDevCatalog {
    super::document::ModelsDevCatalog::from_json_value(api)
}

fn upstream_metadata_from_api(api: &Value, provider: &str, model: &str) -> Option<ModelMetadata> {
    upstream_row_from_api(&catalog(api), provider, model)
}

fn cached_upstream_model_metadata(provider: &str, model: &str) -> Option<ModelMetadata> {
    cached_upstream_row(provider, model, CacheFreshness::AllowStale)
}

fn current_cached_upstream_model_metadata(provider: &str, model: &str) -> Option<ModelMetadata> {
    cached_upstream_row(provider, model, CacheFreshness::CurrentOnly)
}

fn write_cached_upstream_model_metadata(provider: &str, model: &str, metadata: &ModelMetadata) {
    write_cached_model_metadata_for_tests(provider, model, metadata);
}

fn deprecated_provider_models_from_api(api: &Value, provider: &str) -> HashSet<String> {
    super::document::deprecated_provider_models(&catalog(api), provider)
}

fn hydrate_catalog_from_api(api: &Value) -> usize {
    hydrate_catalog_with_canonical(api, &json!({}))
}

fn hydrate_catalog_with_canonical(api: &Value, canonical: &Value) -> usize {
    hydrate::hydrate_catalog_from_api(
        &catalog(api),
        &super::document::ModelsDevCanonicalCatalog::from_json_value(canonical),
    )
}

// Covers: one junk models.dev row or field type must not fail the catalog
// Owner: models.dev catalog parse
#[test]
fn malformed_catalog_rows_stay_lenient() {
    let api = json!({
        "openai": {
            "npm": "@ai-sdk/openai",
            "models": {
                "good": { "name": "Good", "reasoning": false },
                "not-object": "nope",
                "bad-fields": {
                    "name": 7,
                    "reasoning": "yes",
                    "limit": { "context": "big", "output": 128 },
                    "cost": "free",
                    "reasoning_options": { "type": "effort" }
                },
                "bad-option": {
                    "name": "Bad option",
                    "reasoning": true,
                    "reasoning_options": ["toggle"]
                }
            }
        },
        "not-a-provider": ["skip"]
    });

    assert_eq!(
        model_metadata_from_api(&api, "openai", "good").and_then(|metadata| metadata.display_name),
        Some("Good".to_string())
    );
    assert_eq!(model_metadata_from_api(&api, "openai", "not-object"), None);

    let bad = model_metadata_from_api(&api, "openai", "bad-fields").unwrap();
    assert_eq!(
        bad,
        ModelMetadata {
            display_name: None,
            advertised_context_window: None,
            effective_context_window: None,
            usable_context_window: None,
            long_context_threshold: None,
            max_output_tokens: Some(128),
            cost_default: None,
            cost_long_context: None,
            supported_reasoning_levels: None,
            reasoning_off_behavior: ReasoningOffBehavior::Omit,
            reasoning_capabilities_known: false,
            reasoning_metadata_complete: false,
            sdk_package: Some("@ai-sdk/openai".to_string()),
            image_input: ImageInput::Unknown,
            reasoning_control: ReasoningControl::Effort,
        }
    );

    let bad_option = model_metadata_from_api(&api, "openai", "bad-option").unwrap();
    assert_eq!(bad_option.display_name, Some("Bad option".to_string()));
    assert_eq!(bad_option.supported_reasoning_levels, None);
    assert!(!bad_option.reasoning_capabilities_known);
    assert!(!bad_option.reasoning_metadata_complete);
}

// Covers: hydrate carries models.dev `modalities.input` into the cached
// metadata's image_input; a missing or malformed list stays unknown
// instead of guessing text-only
// Owner: models.dev catalog cache
#[test]
fn image_input_follows_advertised_input_modalities() {
    let api = json!({
        "anthropic": {
            "models": {
                "vision": { "modalities": { "input": ["text", "image", "pdf"] } },
                "text-only": { "modalities": { "input": ["text"] } },
                "no-modalities": {},
                "no-input": { "modalities": { "output": ["text"] } },
                "malformed": { "modalities": { "input": "image" } }
            }
        }
    });

    let cache = tempfile::tempdir().unwrap();
    with_models_dev_cache_dir(cache.path().to_path_buf(), || {
        assert!(hydrate_catalog_from_api(&api) > 0);
        for (model, expected) in [
            ("vision", ImageInput::Supported),
            ("text-only", ImageInput::Unsupported),
            ("no-modalities", ImageInput::Unknown),
            ("no-input", ImageInput::Unknown),
            ("malformed", ImageInput::Unknown),
            ("uncatalogued", ImageInput::Unknown),
        ] {
            let image_input = cached_model_metadata("anthropic", model)
                .map(|metadata| metadata.image_input)
                .unwrap_or_default();
            assert_eq!(image_input, expected, "{model}");
        }
    });
}

// Covers: models.dev reasoning options map to capabilities per provider policy:
// first effort option wins, toggle adds Off only when advertised, `none`
// becomes the Off wire value (and only then sends an effort for Off), unknown
// efforts or schemas stay Unknown, and providers that ignore reasoning are not
// configurable. Each row asserts capabilities, off behaviour, the Off wire
// effort and catalog completeness together.
// Owner: models.dev catalog parse
#[test]
fn reasoning_options_map_to_capabilities() {
    use ReasoningLevel::{High, Low, Max, Medium, Off, Xhigh};

    let levels =
        |levels: Vec<ReasoningLevel>| ReasoningCapabilities::Levels(ReasoningLevelSet::new(levels));
    let options = |options: Value| json!({"reasoning": true, "reasoning_options": options});
    let effort = |values: Value| options(json!([{"type": "effort", "values": values}]));
    let toggle_and_effort =
        |values: Value| options(json!([{"type": "toggle"}, {"type": "effort", "values": values}]));
    let cases = [
        (
            "first effort option wins",
            ("openai", "gpt-test"),
            options(json!([
                {"type": "effort", "values": ["low"]},
                {"type": "effort", "values": ["high"]},
            ])),
            levels(vec![Low]),
            ReasoningOffBehavior::Omit,
            None,
            true,
        ),
        (
            "effort without values falls back to toggle",
            ("openai", "gpt-test"),
            options(json!([{"type": "effort"}, {"type": "toggle"}])),
            levels(vec![Off, Max]),
            ReasoningOffBehavior::Omit,
            None,
            true,
        ),
        (
            "exact toggle beside effort does not imply off",
            ("moonshotai", "kimi-k3"),
            toggle_and_effort(json!(["low", "high", "max"])),
            levels(vec![Low, High, Max]),
            ReasoningOffBehavior::Omit,
            None,
            true,
        ),
        (
            "exact effort without toggle",
            ("xai", "grok-4.5"),
            effort(json!(["low", "medium", "high"])),
            levels(vec![Low, Medium, High]),
            ReasoningOffBehavior::Omit,
            None,
            true,
        ),
        (
            "toggle-off provider keeps off",
            ("xai", "grok-4.3"),
            toggle_and_effort(json!(["low", "high"])),
            levels(vec![Off, Low, High]),
            ReasoningOffBehavior::Omit,
            None,
            true,
        ),
        (
            "provider path ignores reasoning",
            ("github-copilot", "gpt-test"),
            effort(json!(["none", "low", "high"])),
            ReasoningCapabilities::NotConfigurable,
            ReasoningOffBehavior::EffortNone,
            Some("none"),
            true,
        ),
        (
            "none effort is off on the wire",
            ("openai", "gpt-test"),
            effort(json!(["none", "low", "high", "xhigh"])),
            levels(vec![Off, Low, High, Xhigh]),
            ReasoningOffBehavior::EffortNone,
            Some("none"),
            true,
        ),
        (
            "efforts without none do not inject off",
            ("openai", "gpt-test"),
            effort(json!(["low", "medium", "high", "xhigh"])),
            levels(vec![Low, Medium, High, Xhigh]),
            ReasoningOffBehavior::Omit,
            None,
            true,
        ),
        (
            "unknown effort leaves capabilities incomplete",
            ("xai", "grok-test"),
            effort(json!(["low", "turbo", "high"])),
            ReasoningCapabilities::Unknown,
            ReasoningOffBehavior::Omit,
            None,
            false,
        ),
        (
            "empty options are not configurable",
            ("openai", "gpt-test"),
            options(json!([])),
            ReasoningCapabilities::NotConfigurable,
            ReasoningOffBehavior::Omit,
            None,
            true,
        ),
        (
            "anthropic effort stays unknown but complete",
            ("anthropic", "claude-test"),
            effort(json!(["low", "medium", "high"])),
            ReasoningCapabilities::Unknown,
            ReasoningOffBehavior::Omit,
            None,
            true,
        ),
        (
            "unknown option schema stays unknown",
            ("anthropic", "claude-test"),
            options(json!([{"type": "budget_tokens", "min": 1024}])),
            ReasoningCapabilities::Unknown,
            ReasoningOffBehavior::Omit,
            None,
            true,
        ),
        (
            "non-reasoning model is not configurable",
            ("openai", "gpt-test"),
            json!({"reasoning": false}),
            ReasoningCapabilities::NotConfigurable,
            ReasoningOffBehavior::Omit,
            None,
            true,
        ),
        (
            "reasoning without options is unknown",
            ("xai", "grok-4.5"),
            json!({"reasoning": true, "limit": {"context": 500000, "output": 500000}}),
            ReasoningCapabilities::Unknown,
            ReasoningOffBehavior::Omit,
            None,
            false,
        ),
    ];

    for (case, (provider, model_id), model, capabilities, off_behavior, off_effort, complete) in
        cases
    {
        let api = json!({ provider: { "models": { model_id: model } } });
        let metadata = model_metadata_from_api(&api, provider, model_id).unwrap();
        assert_eq!(
            (
                metadata.reasoning_capabilities(),
                metadata.reasoning_off_behavior,
                metadata.reasoning_effort(Off),
                metadata.reasoning_metadata_complete,
            ),
            (capabilities, off_behavior, off_effort, complete),
            "{case}"
        );
    }
}

#[test]
fn deprecated_provider_models_only_returns_exact_deprecation_flags() {
    let api = json!({
        "google": {
            "models": {
                "gemini-active": {},
                "gemini-alpha": {"status": "alpha"},
                "gemini-beta": {"status": "beta"},
                "gemini-retired": {"status": "deprecated"}
            }
        }
    });

    assert_eq!(
        deprecated_provider_models_from_api(&api, "google"),
        HashSet::from(["gemini-retired".to_string()])
    );
    assert_eq!(
        deprecated_provider_models_from_api(&api, "missing"),
        HashSet::new()
    );
}

#[test]
fn models_dev_parses_the_catalog_name_and_rejects_blank_ones() {
    for (case, model, expected) in [
        (
            "plain",
            json!({ "name": "GPT-5.6 Sol" }),
            Some("GPT-5.6 Sol"),
        ),
        (
            "trimmed",
            json!({ "name": "  GPT-5.6 Sol  " }),
            Some("GPT-5.6 Sol"),
        ),
        ("blank", json!({ "name": "   " }), None),
        ("null", json!({ "name": null }), None),
        ("non-string", json!({ "name": 7 }), None),
        ("missing", json!({}), None),
    ] {
        let api = json!({ "openai": { "models": { "gpt-5.6-sol": model } } });

        let metadata = model_metadata_from_api(&api, "openai", "gpt-5.6-sol").unwrap();

        assert_eq!(metadata.display_name.as_deref(), expected, "{case}");
    }
}

// Covers: models.dev npm inherits from the provider document unless a model overrides it
// Owner: models.dev catalog policy
#[test]
fn models_dev_resolves_sdk_package_from_provider_and_model_npm() {
    use super::CatalogSdkAdapter;

    let api = json!({
        "opencode-go": {
            "npm": "@ai-sdk/openai-compatible",
            "models": {
                "kimi-k2.7-code": {
                    "name": "Kimi K2.7 Code",
                    "reasoning": true,
                    "reasoning_options": []
                },
                "grok-4.5": {
                    "name": "Grok 4.5",
                    "reasoning": true,
                    "reasoning_options": [{"type": "effort", "values": ["low", "high"]}],
                    "provider": { "npm": "@ai-sdk/openai" }
                },
                "minimax-m3": {
                    "name": "MiniMax-M3",
                    "reasoning": true,
                    "reasoning_options": [{"type": "toggle"}],
                    "npm": "@ai-sdk/anthropic"
                }
            }
        }
    });

    let inherited = model_metadata_from_api(&api, "opencode-go", "kimi-k2.7-code").unwrap();
    let responses = model_metadata_from_api(&api, "opencode-go", "grok-4.5").unwrap();
    let messages = model_metadata_from_api(&api, "opencode-go", "minimax-m3").unwrap();

    assert_eq!(
        inherited.sdk_package.as_deref(),
        Some("@ai-sdk/openai-compatible")
    );
    assert_eq!(responses.sdk_package.as_deref(), Some("@ai-sdk/openai"));
    assert_eq!(messages.sdk_package.as_deref(), Some("@ai-sdk/anthropic"));
    assert_eq!(
        inherited.cost_default, None,
        "cost still comes from catalog fields, not npm"
    );
    assert_eq!(
        [
            CatalogSdkAdapter::from_sdk_package(inherited.sdk_package.as_deref()),
            CatalogSdkAdapter::from_sdk_package(responses.sdk_package.as_deref()),
            CatalogSdkAdapter::from_sdk_package(messages.sdk_package.as_deref()),
            CatalogSdkAdapter::from_sdk_package(None),
            CatalogSdkAdapter::from_sdk_package(Some("@ai-sdk/unknown")),
        ],
        [
            CatalogSdkAdapter::OpenAiCompatible,
            CatalogSdkAdapter::OpenAiResponses,
            CatalogSdkAdapter::AnthropicMessages,
            CatalogSdkAdapter::OpenAiCompatible,
            CatalogSdkAdapter::OpenAiCompatible,
        ]
    );
}

#[test]
fn provider_facing_cache_keys_are_order_independent() {
    let api = json!({
        "anthropic": {
            "models": {
                "claude-test": {
                    "reasoning": true,
                    "reasoning_options": [{
                        "type": "effort",
                        "values": ["low", "high"]
                    }]
                }
            }
        }
    });
    let anthropic = upstream_metadata_from_api(&api, "anthropic", "claude-test").unwrap();
    let openrouter =
        upstream_metadata_from_api(&api, "openrouter", "anthropic/claude-test").unwrap();
    assert_eq!(
        anthropic.reasoning_capabilities(),
        ReasoningCapabilities::Unknown
    );
    assert_eq!(
        openrouter.reasoning_capabilities(),
        ReasoningCapabilities::Levels(ReasoningLevelSet::new(vec![
            ReasoningLevel::Off,
            ReasoningLevel::Low,
            ReasoningLevel::High,
        ]))
    );

    for (name, writes) in [
        ("anthropic-first", [(&anthropic, &openrouter)]),
        ("openrouter-first", [(&openrouter, &anthropic)]),
    ] {
        let cache = tempfile::tempdir().unwrap();
        with_models_dev_cache_dir(cache.path().to_path_buf(), || {
            let (first, second) = writes[0];
            if name == "anthropic-first" {
                write_cached_upstream_model_metadata("anthropic", "claude-test", first);
                write_cached_upstream_model_metadata("openrouter", "anthropic/claude-test", second);
            } else {
                write_cached_upstream_model_metadata("openrouter", "anthropic/claude-test", first);
                write_cached_upstream_model_metadata("anthropic", "claude-test", second);
            }

            assert_eq!(
                cached_upstream_model_metadata("anthropic", "claude-test")
                    .unwrap()
                    .reasoning_capabilities(),
                ReasoningCapabilities::Unknown
            );
            assert_eq!(
                cached_upstream_model_metadata("openrouter", "anthropic/claude-test")
                    .unwrap()
                    .reasoning_capabilities(),
                openrouter.reasoning_capabilities()
            );
        });
    }
}

#[test]
fn stale_rows_remain_available_as_offline_fallback() {
    let cache = tempfile::tempdir().unwrap();
    with_models_dev_cache_dir(cache.path().to_path_buf(), || {
        let stale = ModelMetadata {
            advertised_context_window: Some(200_000),
            reasoning_capabilities_known: false,
            reasoning_metadata_complete: false,
            ..ModelMetadata::default()
        };
        write_cached_upstream_model_metadata("anthropic", "claude-test", &stale);
        assert_eq!(
            current_cached_upstream_model_metadata("anthropic", "claude-test"),
            None
        );
        assert_eq!(
            cached_upstream_model_metadata("anthropic", "claude-test"),
            Some(stale)
        );

        let stale_exact = ModelMetadata {
            supported_reasoning_levels: Some(vec![ReasoningLevel::Low, ReasoningLevel::High]),
            reasoning_capabilities_known: true,
            reasoning_metadata_complete: false,
            ..ModelMetadata::default()
        };
        write_cached_upstream_model_metadata("xai", "stale-exact", &stale_exact);
        assert_eq!(
            cached_reasoning_capabilities("xai", "stale-exact"),
            stale_exact.reasoning_capabilities()
        );
        assert_eq!(
            current_reasoning_capabilities("xai", "stale-exact"),
            ReasoningCapabilities::Unknown
        );
    });
}

// Covers: rows written before a provider's reasoning policy changed are stale
// (so they rehydrate) yet stay readable as an offline fallback: Poolside v5
// rows, and Unknown-era Token Plan rows that must not block ExactAdvertised
// Owner: models.dev cache freshness
#[test]
fn rows_older_than_a_reasoning_policy_change_are_stale() {
    for (provider, model, cache_version, needs_refresh, old_metadata) in [
        (
            "poolside",
            "laguna-s-2.1",
            5,
            None,
            ModelMetadata {
                reasoning_capabilities_known: true,
                reasoning_metadata_complete: true,
                ..ModelMetadata::default()
            },
        ),
        (
            "qwen-token-plan",
            "qwen3.8-max",
            6,
            Some(true),
            // Shape written while catalog_reasoning was Unknown: complete, but no levels.
            ModelMetadata {
                reasoning_capabilities_known: false,
                reasoning_metadata_complete: true,
                ..ModelMetadata::default()
            },
        ),
    ] {
        let cache = tempfile::tempdir().unwrap();
        with_models_dev_cache_dir(cache.path().to_path_buf(), || {
            write_cached_upstream_model_metadata(provider, model, &old_metadata);
            with_models_dev_cache(|connection| {
                connection.execute(
                    "update model_metadata set cache_version = ?1
                     where provider = ?2 and model = ?3",
                    rusqlite::params![cache_version, provider, model],
                )
            })
            .unwrap()
            .unwrap();

            assert_eq!(
                current_cached_upstream_model_metadata(provider, model),
                None,
                "{provider}"
            );
            if let Some(needs_refresh) = needs_refresh {
                assert_eq!(
                    model_metadata_needs_refresh(provider, model),
                    needs_refresh,
                    "{provider}"
                );
            }
            assert_eq!(
                cached_upstream_model_metadata(provider, model),
                Some(old_metadata.clone()),
                "{provider}"
            );
        });
    }
}

#[test]
fn provider_context_length_overrides_generic_effective_context() {
    let cache_dir = tempfile::tempdir().unwrap();
    with_provider_models_cache_dir_for_tests(cache_dir.path().to_path_buf(), || {
        let fallback = apply_overrides(
            "kimi-code",
            "k3",
            ModelMetadata {
                advertised_context_window: Some(1_048_576),
                effective_context_window: Some(1_048_576),
                ..ModelMetadata::default()
            },
        );
        assert_eq!(fallback.effective_context_window, Some(262_144));

        replace_cached_provider_models_for_tests(
            "kimi-code",
            &[ProviderModel {
                provider: "kimi-code".into(),
                model: "k3".into(),
                display_name: "Kimi K3".into(),
                context_window: Some(262_144),
                max_output_tokens: None,
                reasoning_capabilities: ReasoningCapabilities::Unknown,
            }],
        )
        .unwrap();

        let metadata = apply_overrides(
            "kimi-code",
            "k3",
            ModelMetadata {
                advertised_context_window: Some(1_048_576),
                effective_context_window: Some(1_048_576),
                ..ModelMetadata::default()
            },
        );

        assert_eq!(metadata.advertised_context_window, Some(1_048_576));
        assert_eq!(metadata.effective_context_window, Some(262_144));
        assert_eq!(metadata.display_context_window(), Some(262_144));
    });
}

// Covers: fractional prices survive the `arbitrary_precision` number shape the
// `rho` binary parses with (fixtures go through JSON text, see `catalog`).
// Owner: models.dev parser
#[test]
fn models_dev_parses_long_context_cost_tiers() {
    let api = json!({
        "xai": {
            "models": {
                "grok-4.5": {
                    "reasoning": true,
                    "reasoning_options": [{
                        "type": "effort",
                        "values": ["low", "medium", "high"]
                    }],
                    "limit": { "context": 500000, "output": 500000 },
                    "cost": {
                        "input": 2.0,
                        "output": 6.25,
                        "cache_read": 0.5,
                        "tiers": [{
                            "input": 4.0,
                            "output": 12.0,
                            "cache_read": 1.0,
                            "tier": { "type": "context", "size": 200000 }
                        }],
                        // Different rates so a context_over-first parse cannot pass.
                        "context_over_200k": {
                            "input": 9.0,
                            "output": 18.0,
                            "cache_read": 3.0
                        }
                    }
                }
            }
        }
    });

    let metadata = model_metadata_from_api(&api, "xai", "grok-4.5").unwrap();

    assert_eq!(
        metadata,
        ModelMetadata {
            display_name: None,
            advertised_context_window: Some(500_000),
            effective_context_window: Some(500_000),
            usable_context_window: None,
            long_context_threshold: Some(200_000),
            max_output_tokens: Some(500_000),
            cost_default: Some(ModelCost {
                input_micros_per_m: Some(2_000_000),
                output_micros_per_m: Some(6_250_000),
                cache_read_micros_per_m: Some(500_000),
                cache_write_micros_per_m: None,
            }),
            cost_long_context: Some(ModelCost {
                input_micros_per_m: Some(4_000_000),
                output_micros_per_m: Some(12_000_000),
                cache_read_micros_per_m: Some(1_000_000),
                cache_write_micros_per_m: None,
            }),
            supported_reasoning_levels: Some(vec![
                ReasoningLevel::Low,
                ReasoningLevel::Medium,
                ReasoningLevel::High,
            ]),
            reasoning_off_behavior: ReasoningOffBehavior::Omit,
            reasoning_capabilities_known: true,
            reasoning_metadata_complete: true,
            sdk_package: None,
            image_input: ImageInput::Unknown,
            reasoning_control: ReasoningControl::Effort,
        }
    );
    assert_eq!(
        metadata
            .cost_for_input_tokens(200_001)
            .unwrap()
            .input_micros_per_m,
        Some(4_000_000)
    );
    assert_eq!(
        metadata
            .cost_for_input_tokens(200_000)
            .unwrap()
            .input_micros_per_m,
        Some(2_000_000)
    );
}

#[test]
fn rehydrates_when_cache_version_is_stale_or_metadata_is_incomplete() {
    let complete = ModelMetadata {
        supported_reasoning_levels: Some(vec![
            ReasoningLevel::Off,
            ReasoningLevel::Low,
            ReasoningLevel::Medium,
            ReasoningLevel::High,
        ]),
        reasoning_capabilities_known: true,
        reasoning_metadata_complete: true,
        ..ModelMetadata::default()
    };
    let missing_flag = ModelMetadata {
        supported_reasoning_levels: Some(vec![ReasoningLevel::Off, ReasoningLevel::High]),
        reasoning_capabilities_known: false,
        ..ModelMetadata::default()
    };
    let intentional_unknown = ModelMetadata {
        supported_reasoning_levels: None,
        reasoning_capabilities_known: false,
        reasoning_metadata_complete: true,
        ..ModelMetadata::default()
    };
    let sealed_null_without_flag = ModelMetadata {
        supported_reasoning_levels: None,
        reasoning_capabilities_known: false,
        ..ModelMetadata::default()
    };

    assert!(should_rehydrate_cached_metadata(1, &complete));
    assert!(should_rehydrate_cached_metadata(
        MODEL_METADATA_CACHE_VERSION,
        &missing_flag
    ));
    assert!(should_rehydrate_cached_metadata(
        MODEL_METADATA_CACHE_VERSION,
        &sealed_null_without_flag
    ));
    assert!(!should_rehydrate_cached_metadata(
        MODEL_METADATA_CACHE_VERSION,
        &complete
    ));
    // Provider policies may intentionally resolve complete metadata to Unknown;
    // those rows must not thrash on rehydrate.
    assert!(!should_rehydrate_cached_metadata(
        MODEL_METADATA_CACHE_VERSION,
        &intentional_unknown
    ));
}

#[test]
fn authenticated_provider_levels_replace_generic_catalog_levels() {
    let cache_dir = std::env::temp_dir().join(format!(
        "rho-models-dev-provider-reasoning-{}",
        std::process::id()
    ));
    with_provider_models_cache_dir_for_tests(cache_dir.clone(), || {
        replace_cached_provider_models_for_tests(
            "kimi-code",
            &[ProviderModel {
                provider: "kimi-code".into(),
                model: "k3".into(),
                display_name: "Kimi K3".into(),
                context_window: None,
                max_output_tokens: None,
                reasoning_capabilities: ReasoningCapabilities::Levels(
                    crate::model::ReasoningLevelSet::new(vec![
                        ReasoningLevel::Off,
                        ReasoningLevel::Low,
                        ReasoningLevel::High,
                        ReasoningLevel::Max,
                    ]),
                ),
            }],
        )
        .unwrap();

        let metadata = apply_overrides(
            "kimi-code",
            "k3",
            ModelMetadata {
                supported_reasoning_levels: Some(vec![ReasoningLevel::Off, ReasoningLevel::Max]),
                reasoning_capabilities_known: true,
                ..ModelMetadata::default()
            },
        );

        assert_eq!(
            metadata.supported_reasoning_levels,
            Some(vec![
                ReasoningLevel::Off,
                ReasoningLevel::Low,
                ReasoningLevel::High,
                ReasoningLevel::Max,
            ])
        );
    });
    let _ = std::fs::remove_dir_all(cache_dir);
}

#[test]
fn local_reasoning_override_replaces_provider_levels_exactly() {
    let provider_metadata = ModelMetadata {
        supported_reasoning_levels: Some(vec![
            ReasoningLevel::Off,
            ReasoningLevel::Low,
            ReasoningLevel::High,
            ReasoningLevel::Max,
        ]),
        reasoning_capabilities_known: true,
        ..ModelMetadata::default()
    };
    let table =
        toml::from_str::<toml::Value>(r#"supported_reasoning_levels = ["medium", "xhigh"]"#)
            .unwrap();

    let metadata = overrides::merge_toml_override(provider_metadata, table.as_table().unwrap());

    assert_eq!(
        metadata.supported_reasoning_levels,
        Some(vec![ReasoningLevel::Medium, ReasoningLevel::Xhigh])
    );
    assert!(metadata.reasoning_capabilities_known);
}

// Covers: a multi-table models.toml must resolve per-model overrides, not silently parse to None
// Owner: local models.toml override parsing
#[test]
fn local_models_document_resolves_the_requested_model_table() {
    let document = r#"
[models."openai/gpt-5"]
usable_context_window = 200000

[models."anthropic/claude-sonnet-4-5"]
catalog = "anthropic"
supported_reasoning_levels = ["low", "high"]
"#;

    let table = overrides::model_override_from_document(document, "anthropic", "claude-sonnet-4-5");

    let expected = toml::from_str::<toml::Table>(
        r#"
catalog = "anthropic"
supported_reasoning_levels = ["low", "high"]
"#,
    )
    .unwrap();
    assert_eq!(table, Some(expected));
    assert_eq!(
        overrides::model_override_from_document(document, "openai", "missing"),
        None
    );
}

// Covers: Token Plan qwen3.8-max must expose only models.dev effort levels
// Owner: models.dev catalog policy
#[test]
fn qwen_token_plan_qwen38_max_uses_exact_advertised_efforts() {
    let api = json!({
        "alibaba-token-plan": {
            "models": {
                "qwen3.8-max": {
                    "reasoning": true,
                    "reasoning_options": [
                        { "type": "toggle" },
                        {
                            "type": "effort",
                            "values": ["low", "medium", "xhigh"]
                        },
                        {
                            "type": "budget_tokens",
                            "min": 0,
                            "max": 262144
                        }
                    ]
                },
                "qwen3.8-max-preview": {
                    "reasoning": true,
                    "reasoning_options": [
                        {
                            "type": "effort",
                            "values": ["low", "medium", "xhigh"]
                        }
                    ]
                }
            }
        }
    });

    let max = upstream_metadata_from_api(&api, "qwen-token-plan", "qwen3.8-max").unwrap();
    assert_eq!(
        max.reasoning_capabilities(),
        ReasoningCapabilities::Levels(ReasoningLevelSet::new(vec![
            ReasoningLevel::Low,
            ReasoningLevel::Medium,
            ReasoningLevel::Xhigh,
        ]))
    );

    let preview =
        upstream_metadata_from_api(&api, "qwen-token-plan", "qwen3.8-max-preview").unwrap();
    assert_eq!(
        preview.reasoning_capabilities(),
        ReasoningCapabilities::Levels(ReasoningLevelSet::new(vec![
            ReasoningLevel::Low,
            ReasoningLevel::Medium,
            ReasoningLevel::Xhigh,
        ]))
    );
}

// Covers: UI prefers current-known capabilities and only then a stale-known cache row
// Owner: models.dev capability lookup
#[test]
fn known_reasoning_capabilities_prefers_current_then_stale_known() {
    let cache = tempfile::tempdir().unwrap();
    with_models_dev_cache_dir(cache.path().to_path_buf(), || {
        let stale_exact = ModelMetadata {
            supported_reasoning_levels: Some(vec![ReasoningLevel::Low, ReasoningLevel::High]),
            reasoning_capabilities_known: true,
            reasoning_metadata_complete: false,
            ..ModelMetadata::default()
        };
        write_cached_upstream_model_metadata("xai", "stale-exact", &stale_exact);

        assert_eq!(
            current_reasoning_capabilities("xai", "stale-exact"),
            ReasoningCapabilities::Unknown
        );
        assert_eq!(
            known_reasoning_capabilities("xai", "stale-exact"),
            stale_exact.reasoning_capabilities()
        );
        assert_eq!(
            known_reasoning_metadata("xai", "stale-exact")
                .map(|metadata| metadata.supported_reasoning_levels),
            Some(stale_exact.supported_reasoning_levels.clone())
        );

        let current_exact = ModelMetadata {
            supported_reasoning_levels: Some(vec![
                ReasoningLevel::Minimal,
                ReasoningLevel::Medium,
                ReasoningLevel::Xhigh,
            ]),
            reasoning_capabilities_known: true,
            reasoning_metadata_complete: true,
            ..ModelMetadata::default()
        };
        write_cached_upstream_model_metadata("xai", "current-exact", &current_exact);
        assert_eq!(
            known_reasoning_capabilities("xai", "current-exact"),
            current_exact.reasoning_capabilities()
        );

        assert_eq!(
            known_reasoning_capabilities("xai", "missing-model"),
            ReasoningCapabilities::Unknown
        );
        assert_eq!(known_reasoning_metadata("xai", "missing-model"), None);
    });
}

// Covers: a provider whose models live under a different models.dev key still
// resolves names. `openai-codex` sells OpenAI models through Codex OAuth and
// has no models.dev entry of its own; it reads `openai` upstream.
#[test]
fn providers_that_read_another_upstream_catalog_still_get_names() {
    let api = json!({
        "openai": {
            "models": {
                "gpt-5.6-luna": {
                    "name": "GPT-5.6 Luna",
                    "reasoning": true,
                    "reasoning_options": [{"type": "effort", "values": ["low", "high"]}]
                }
            }
        }
    });

    let metadata = upstream_metadata_from_api(&api, "openai-codex", "gpt-5.6-luna")
        .expect("openai-codex reads the openai catalog");

    assert_eq!(metadata.display_name.as_deref(), Some("GPT-5.6 Luna"));
    assert!(metadata.reasoning_metadata_complete);

    // The row is cached and read back under the Rho provider name, not the
    // upstream one, so a lookup for `openai-codex` finds it.
    let cache = tempfile::tempdir().unwrap();
    with_models_dev_cache_dir(cache.path().to_path_buf(), || {
        write_cached_upstream_model_metadata("openai-codex", "gpt-5.6-luna", &metadata);

        assert_eq!(
            cached_model_metadata("openai-codex", "gpt-5.6-luna")
                .and_then(|metadata| metadata.display_name)
                .as_deref(),
            Some("GPT-5.6 Luna")
        );
        // A model with no cached row has no name, even though provider
        // capability fallbacks still give it other metadata.
        assert_eq!(
            cached_model_metadata("openai-codex", "gpt-5.6-terra")
                .and_then(|metadata| metadata.display_name),
            None
        );
    });
}

// Covers: the prefetch must skip the network when a full snapshot is already
// current. Startup calls it on every launch.
// Owner: models.dev catalog prefetch
#[tokio::test]
async fn prefetch_does_nothing_when_every_target_is_current() {
    let _lock = crate::provider::custom_provider_registry_test_lock();
    let cache = tempfile::tempdir().unwrap();
    let current = ModelMetadata {
        display_name: Some("GPT-5.6 Luna".into()),
        supported_reasoning_levels: Some(vec![ReasoningLevel::Low, ReasoningLevel::High]),
        reasoning_capabilities_known: true,
        reasoning_metadata_complete: true,
        ..ModelMetadata::default()
    };

    // The cache dir is thread-local, so the write and the check share a thread.
    // A network call would be the only way this could fail offline.
    let written = with_models_dev_cache_dir(cache.path().to_path_buf(), || {
        write_cached_upstream_model_metadata("openai-codex", "gpt-5.6-luna", &current);
        mark_catalog_snapshot_current_for_tests();
        // Duplicates collapse before any freshness check.
        let targets = vec![
            ("openai-codex".to_string(), "gpt-5.6-luna".to_string()),
            ("openai-codex".to_string(), "gpt-5.6-luna".to_string()),
        ];
        futures_util::future::FutureExt::now_or_never(prefetch_model_metadata(targets))
    });

    assert_eq!(
        written,
        Some(0),
        "a fully current target list must resolve without awaiting the network"
    );
}

// Covers: one models.dev document hydrates every registered provider that
// reads that upstream, including provider-facing aliases (openai-codex) and
// NotConfigurable providers that still have catalog names.
// Owner: models.dev full catalog hydrate
#[test]
fn hydrate_writes_complete_rows_for_every_registered_provider() {
    let api = json!({
        "openai": {
            "models": {
                "gpt-hydrate": {
                    "name": "GPT Hydrate",
                    "reasoning": false
                }
            }
        },
        "github-copilot": {
            "models": {
                "copilot-hydrate": {
                    "name": "Copilot Hydrate",
                    "reasoning": true,
                    "reasoning_options": [{
                        "type": "effort",
                        "values": ["none", "low", "high"]
                    }]
                }
            }
        },
        "moonshotai": {
            "models": {
                "kimi-k3": {
                    "name": "Kimi K3",
                    "reasoning": true,
                    "reasoning_options": [{
                        "type": "effort",
                        "values": ["low", "high", "max"]
                    }]
                }
            }
        }
    });

    let cache = tempfile::tempdir().unwrap();
    with_models_dev_cache_dir(cache.path().to_path_buf(), || {
        let written = hydrate_catalog_from_api(&api);
        assert!(
            written >= 3,
            "expected multiple provider-facing rows, wrote {written}"
        );

        assert_eq!(
            cached_model_metadata("openai", "gpt-hydrate")
                .and_then(|metadata| metadata.display_name)
                .as_deref(),
            Some("GPT Hydrate")
        );
        assert_eq!(
            cached_model_metadata("openai-codex", "gpt-hydrate")
                .and_then(|metadata| metadata.display_name)
                .as_deref(),
            Some("GPT Hydrate")
        );
        assert_eq!(
            cached_model_metadata("github-copilot", "copilot-hydrate")
                .and_then(|metadata| metadata.display_name)
                .as_deref(),
            Some("Copilot Hydrate")
        );
        // Provider-facing Kimi alias beside the upstream catalog id.
        assert_eq!(
            cached_model_metadata("kimi-code", "k3")
                .and_then(|metadata| metadata.display_name)
                .as_deref(),
            Some("Kimi K3")
        );
    });
}

// Covers: OpenCode Go toggle-only rows still hydrate when they name an SDK package
// Owner: models.dev catalog policy
#[test]
fn hydrate_writes_opencode_go_rows_that_only_advertise_sdk_package() {
    let api = json!({
        "opencode-go": {
            "npm": "@ai-sdk/openai-compatible",
            "models": {
                "minimax-m3": {
                    "name": "MiniMax-M3",
                    "reasoning": true,
                    "reasoning_options": [{"type": "toggle"}],
                    "provider": { "npm": "@ai-sdk/anthropic" },
                    "limit": { "context": 1_000_000, "output": 131_072 },
                    "cost": { "input": 0.3, "output": 1.2 }
                }
            }
        }
    });

    let cache = tempfile::tempdir().unwrap();
    with_models_dev_cache_dir(cache.path().to_path_buf(), || {
        assert!(hydrate_catalog_from_api(&api) >= 1);
        let metadata = cached_model_metadata("opencode-go", "minimax-m3").expect("hydrated");
        assert_eq!(metadata.sdk_package.as_deref(), Some("@ai-sdk/anthropic"));
        assert_eq!(
            metadata
                .cost_default
                .and_then(|cost| cost.input_micros_per_m),
            Some(300_000)
        );
        assert!(metadata.reasoning_metadata_complete);
        assert_eq!(
            metadata.supported_reasoning_levels,
            Some(vec![ReasoningLevel::Off, ReasoningLevel::Max])
        );
    });
}

// Covers: batch metadata writes return 0 and leave no rows when commit fails
// Owner: models.dev cache
#[test]
fn batch_metadata_writes_returns_zero_on_commit_failure() {
    let cache = tempfile::tempdir().unwrap();
    with_models_dev_cache_dir(cache.path().to_path_buf(), || {
        with_models_dev_cache(|conn| {
            conn.execute_batch(
                "PRAGMA foreign_keys = ON;
                 CREATE TABLE parent_fk (id INTEGER PRIMARY KEY);
                 DROP TABLE model_metadata;
                 CREATE TABLE model_metadata (
                     provider text not null,
                     model text not null,
                     metadata_json text not null,
                     updated_at integer not null,
                     cache_version integer not null default 1,
                     parent_id integer references parent_fk(id) deferrable initially deferred default 999,
                     primary key (provider, model)
                 );",
            )
            .unwrap();
        })
        .unwrap();

        let meta = ModelMetadata {
            display_name: Some("Model A".into()),
            advertised_context_window: Some(100_000),
            reasoning_capabilities_known: true,
            reasoning_metadata_complete: true,
            ..ModelMetadata::default()
        };

        let written =
            write_cached_upstream_model_metadata_batch([("provider-x", "model-1", &meta)], None);
        assert_eq!(written, 0, "must report 0 written rows when commit fails");

        assert!(
            cached_upstream_model_metadata("provider-x", "model-1").is_none(),
            "uncommitted rows must not be readable"
        );
    });
}

// Covers: failed catalog hydrate must not advance on-disk snapshot or process readiness
// Owner: models.dev cache
#[test]
fn failed_hydrate_does_not_advance_readiness() {
    let cache = tempfile::tempdir().unwrap();
    with_models_dev_cache_dir(cache.path().to_path_buf(), || {
        with_models_dev_cache(|conn| {
            conn.execute_batch(
                "PRAGMA foreign_keys = ON;
                 CREATE TABLE parent_fk (id INTEGER PRIMARY KEY);
                 DROP TABLE model_metadata;
                 CREATE TABLE model_metadata (
                     provider text not null,
                     model text not null,
                     metadata_json text not null,
                     updated_at integer not null,
                     cache_version integer not null default 1,
                     parent_id integer references parent_fk(id) deferrable initially deferred default 999,
                     primary key (provider, model)
                 );",
            )
            .unwrap();
        })
        .unwrap();

        let api = serde_json::json!({
            "openai": {
                "models": {
                    "gpt-4o": {
                        "name": "GPT-4o",
                        "limit": { "context": 128000, "output": 4096 },
                        "reasoning": false
                    }
                }
            }
        });

        let written = hydrate_catalog_from_api(&api);
        assert_eq!(written, 0);
        assert!(
            !hydrate::catalog_snapshot_is_ready(),
            "snapshot must not be marked ready after failed hydrate"
        );
    });
}

// Covers: hydrate writes only non-Rho slugs that a custom host borrowed
// Owner: models.dev catalog hydrate
#[test]
fn hydrate_writes_borrowed_non_rho_catalog_slugs() {
    let _lock = crate::provider::custom_provider_registry_test_lock();
    crate::provider::reset_custom_openai_compatible_providers_for_tests();
    crate::provider::install_custom_openai_compatible_providers([
        crate::provider::CustomProviderSpec::new("cliproxyapi", Some("llmgateway")),
    ])
    .unwrap();

    let api = json!({
        "llmgateway": {
            "models": {
                "gpt-5.6-sol": {
                    "name": "GPT-5.6 Sol",
                    "reasoning": false,
                    "limit": { "context": 1050000, "input": 922000, "output": 128000 },
                    "cost": { "input": 5.0, "output": 30.0 }
                }
            }
        },
        "azure": {
            "models": {
                "gpt-4o": {
                    "name": "Azure GPT-4o",
                    "reasoning": false,
                    "limit": { "context": 128000, "output": 4096 }
                }
            }
        }
    });

    let cache = tempfile::tempdir().unwrap();
    with_models_dev_cache_dir(cache.path().to_path_buf(), || {
        assert!(hydrate_catalog_from_api(&api) >= 1);
        let metadata =
            cached_upstream_model_metadata("llmgateway", "gpt-5.6-sol").expect("llmgateway row");
        assert_eq!(metadata.display_name.as_deref(), Some("GPT-5.6 Sol"));
        assert_eq!(metadata.effective_context_window, Some(922000));
        assert_eq!(
            metadata
                .cost_default
                .and_then(|cost| cost.input_micros_per_m),
            Some(5_000_000)
        );
        assert!(
            cached_upstream_model_metadata("azure", "gpt-4o").is_none(),
            "unborrowed non-Rho slugs must stay out of the cache"
        );
    });
    crate::provider::reset_custom_openai_compatible_providers_for_tests();
}

// Covers: catalog = "openrouter" writes the models.dev openrouter document
// under the custom host and leaves built-in OpenRouter extract alone.
// Owner: models.dev catalog hydrate
#[test]
fn hydrate_borrowed_openrouter_slug_uses_catalog_document() {
    let _lock = crate::provider::custom_provider_registry_test_lock();
    crate::provider::reset_custom_openai_compatible_providers_for_tests();
    crate::provider::install_custom_openai_compatible_providers([
        crate::provider::CustomProviderSpec::new("cliproxyapi", Some("openrouter")),
    ])
    .unwrap();

    let api = json!({
        "openrouter": {
            "models": {
                "anthropic/claude-test": {
                    "name": "OpenRouter Claude",
                    "reasoning": true,
                    "reasoning_options": [{
                        "type": "effort",
                        "values": ["low", "medium", "high", "xhigh"]
                    }],
                    "limit": { "context": 500000, "output": 500000 },
                    "cost": { "input": 2.0, "output": 6.0 }
                },
                "x-ai/grok-4.6": {
                    "name": "OpenRouter Grok",
                    "reasoning": false,
                    "limit": { "context": 500000, "output": 500000 },
                    "cost": { "input": 2.0, "output": 6.0 }
                }
            }
        },
        "anthropic": {
            "models": {
                "claude-test": {
                    "name": "Direct Claude",
                    "reasoning": true,
                    "reasoning_options": [{
                        "type": "effort",
                        "values": ["low", "high"]
                    }],
                    "limit": { "context": 128000, "output": 4096 }
                }
            }
        },
        "xai": {
            "models": {
                "grok-4.6": {
                    "name": "Direct Grok",
                    "reasoning": false,
                    "limit": { "context": 128000, "output": 4096 }
                }
            }
        }
    });

    let cache = tempfile::tempdir().unwrap();
    with_models_dev_cache_dir(cache.path().to_path_buf(), || {
        assert!(hydrate_catalog_from_api(&api) >= 1);
        for (model, expected_name, expected_levels) in [
            (
                "anthropic/claude-test",
                "OpenRouter Claude",
                // The borrowed row lists no `none`, so custom hosts get no Off.
                Some(vec![
                    ReasoningLevel::Low,
                    ReasoningLevel::Medium,
                    ReasoningLevel::High,
                    ReasoningLevel::Xhigh,
                ]),
            ),
            ("x-ai/grok-4.6", "OpenRouter Grok", None),
        ] {
            let metadata = current_model_metadata("cliproxyapi", model)
                .unwrap_or_else(|| panic!("borrowed openrouter catalog row for {model}"));
            assert_eq!(metadata.display_name.as_deref(), Some(expected_name));
            assert_eq!(metadata.advertised_context_window, Some(500_000));
            assert_eq!(
                metadata
                    .cost_default
                    .and_then(|cost| cost.input_micros_per_m),
                Some(2_000_000)
            );
            assert_eq!(metadata.supported_reasoning_levels, expected_levels);
        }
        let profile = crate::provider::CliProxyApi {
            base_url: &"https://proxy.example/v1".parse().unwrap(),
            api: crate::provider::OpenAiCompatibleApi::Responses,
        };
        let _scope = crate::provider::CustomProviderThreadScope::enter(
            profile.intern_with(std::iter::empty()).unwrap(),
        );
        assert!(cached_model_metadata("cliproxyapi", "anthropic/claude-test").is_none());
        let openrouter = cached_upstream_model_metadata("openrouter", "anthropic/claude-test")
            .expect("built-in openrouter extract still remaps to the owner section");
        assert_eq!(openrouter.display_name.as_deref(), Some("Direct Claude"));
        assert_eq!(openrouter.advertised_context_window, Some(128_000));
        assert!(openrouter.cost_default.is_none());
        let anthropic = cached_upstream_model_metadata("anthropic", "claude-test")
            .expect("first-party anthropic extract still writes its own keys");
        assert_eq!(anthropic.display_name.as_deref(), Some("Direct Claude"));
        assert_eq!(anthropic.advertised_context_window, Some(128_000));
        assert!(anthropic.cost_default.is_none());
    });
    crate::provider::reset_custom_openai_compatible_providers_for_tests();
}

// Covers: a newly borrowed catalog slug must refetch even when the snapshot is fresh
// Owner: models.dev catalog hydrate
#[test]
fn fresh_snapshot_is_not_ready_for_a_new_borrowed_slug() {
    let _lock = crate::provider::custom_provider_registry_test_lock();
    crate::provider::reset_custom_openai_compatible_providers_for_tests();

    let cache = tempfile::tempdir().unwrap();
    with_models_dev_cache_dir(cache.path().to_path_buf(), || {
        mark_catalog_snapshot_current_for_tests();
        assert!(
            hydrate::catalog_snapshot_is_ready(),
            "a current snapshot with no borrowed slugs is ready"
        );

        crate::provider::install_custom_openai_compatible_providers([
            crate::provider::CustomProviderSpec::new("gate-host", Some("gate-catalog")),
        ])
        .unwrap();
        assert!(
            !hydrate::catalog_snapshot_is_ready(),
            "a newly borrowed slug must refetch even when the snapshot is fresh"
        );

        let written = hydrate_catalog_from_api(&json!({
            "gate-catalog": {
                "models": {
                    "gpt-5.6-sol": {
                        "name": "GPT-5.6 Sol",
                        "reasoning": false,
                        "limit": { "context": 1050000, "input": 922000, "output": 128000 }
                    }
                }
            }
        }));
        assert_eq!(written, 1);
        mark_catalog_snapshot_current_for_tests();
        assert!(
            hydrate::catalog_snapshot_is_ready(),
            "recording the borrowed slug must restore readiness"
        );

        crate::provider::install_custom_openai_compatible_providers([
            crate::provider::CustomProviderSpec::new("gate-host", Some("gate-catalog-2")),
        ])
        .unwrap();
        assert!(
            !hydrate::catalog_snapshot_is_ready(),
            "repointing catalog to a new slug must refetch"
        );
    });
    crate::provider::reset_custom_openai_compatible_providers_for_tests();
}

// Covers: a custom host with catalog = slug borrows that models.dev row
// Owner: models.dev catalog rematch
#[test]
fn custom_provider_catalog_slug_borrows_upstream_metadata() {
    let _lock = crate::provider::custom_provider_registry_test_lock();
    crate::provider::reset_custom_openai_compatible_providers_for_tests();
    crate::provider::install_custom_openai_compatible_providers([
        crate::provider::CustomProviderSpec::new("cliproxyapi", Some("llmgateway")),
    ])
    .unwrap();

    let cache = tempfile::tempdir().unwrap();
    with_models_dev_cache_dir(cache.path().to_path_buf(), || {
        write_cached_upstream_model_metadata(
            "llmgateway",
            "gpt-5.6-sol",
            &ModelMetadata {
                display_name: Some("GPT-5.6 Sol".into()),
                advertised_context_window: Some(1_050_000),
                effective_context_window: Some(922_000),
                cost_default: Some(ModelCost {
                    input_micros_per_m: Some(5_000_000),
                    output_micros_per_m: Some(30_000_000),
                    ..ModelCost::default()
                }),
                reasoning_metadata_complete: true,
                ..ModelMetadata::default()
            },
        );

        let metadata =
            current_model_metadata("cliproxyapi", "gpt-5.6-sol").expect("borrowed catalog row");
        assert_eq!(metadata.display_name.as_deref(), Some("GPT-5.6 Sol"));
        assert_eq!(metadata.effective_context_window, Some(922_000));
        assert_eq!(
            metadata
                .cost_default
                .and_then(|cost| cost.input_micros_per_m),
            Some(5_000_000)
        );
        assert!(current_model_metadata("cliproxyapi", "missing").is_none());
    });
    crate::provider::reset_custom_openai_compatible_providers_for_tests();
}

// Covers: models.toml catalog remaps provider and optional model id
// Owner: models.dev catalog rematch
#[test]
fn local_catalog_ref_parses_slug_and_qualified_ids() {
    assert_eq!(
        overrides::parse_catalog_ref("llmgateway", "gpt-5.6-sol"),
        Some(("llmgateway".into(), "gpt-5.6-sol".into()))
    );
    assert_eq!(
        overrides::parse_catalog_ref("anthropic/claude-sonnet-4-5", "alias"),
        Some(("anthropic".into(), "claude-sonnet-4-5".into()))
    );
    assert_eq!(
        overrides::parse_catalog_ref("openrouter/anthropic/claude-sonnet-4", "alias"),
        Some(("openrouter".into(), "anthropic/claude-sonnet-4".into()))
    );
    assert_eq!(overrides::parse_catalog_ref("", "gpt-5.6-sol"), None);
    assert_eq!(overrides::parse_catalog_ref("/model", "gpt-5.6-sol"), None);
}

// Covers: grok-4.7-build-fast has no models.dev row, so it reuses the
// grok-4.7 catalog entry at twice the token price. A cache row stored under
// the fast id is ignored, and a missing grok-4.7 row is not invented.
// Owner: models.dev catalog rematch
#[test]
fn grok_4_7_build_fast_doubles_grok_4_7_catalog_price() {
    let source = ModelMetadata {
        display_name: Some("Grok 4.7".into()),
        advertised_context_window: Some(500_000),
        effective_context_window: Some(500_000),
        long_context_threshold: Some(200_000),
        max_output_tokens: Some(500_000),
        cost_default: Some(ModelCost {
            input_micros_per_m: Some(2_000_000),
            output_micros_per_m: Some(6_000_000),
            cache_read_micros_per_m: Some(500_000),
            cache_write_micros_per_m: None,
        }),
        cost_long_context: Some(ModelCost {
            input_micros_per_m: Some(4_000_000),
            output_micros_per_m: Some(12_000_000),
            cache_read_micros_per_m: Some(1_000_000),
            cache_write_micros_per_m: None,
        }),
        supported_reasoning_levels: Some(vec![
            ReasoningLevel::Low,
            ReasoningLevel::Medium,
            ReasoningLevel::High,
            ReasoningLevel::Xhigh,
        ]),
        reasoning_capabilities_known: true,
        reasoning_metadata_complete: true,
        sdk_package: Some("@ai-sdk/openai".into()),
        ..ModelMetadata::default()
    };
    let mut doubled = source.clone();
    doubled.display_name = None;
    doubled.cost_default = Some(ModelCost {
        input_micros_per_m: Some(4_000_000),
        output_micros_per_m: Some(12_000_000),
        cache_read_micros_per_m: Some(1_000_000),
        cache_write_micros_per_m: None,
    });
    doubled.cost_long_context = Some(ModelCost {
        input_micros_per_m: Some(8_000_000),
        output_micros_per_m: Some(24_000_000),
        cache_read_micros_per_m: Some(2_000_000),
        cache_write_micros_per_m: None,
    });

    let ignored = ModelMetadata {
        display_name: Some("ignored fast row".into()),
        advertised_context_window: Some(1),
        cost_default: Some(ModelCost {
            input_micros_per_m: Some(1),
            ..ModelCost::default()
        }),
        reasoning_metadata_complete: true,
        ..ModelMetadata::default()
    };

    let cache = tempfile::tempdir().unwrap();
    with_models_dev_cache_dir(cache.path().to_path_buf(), || {
        assert!(current_model_metadata("xai", "grok-4.7-build-fast").is_none());
        assert!(model_metadata_needs_refresh("xai", "grok-4.7-build-fast"));

        write_cached_upstream_model_metadata("xai", "grok-4.7-build-fast", &ignored);
        assert!(current_model_metadata("xai", "grok-4.7-build-fast").is_none());
        assert!(model_metadata_needs_refresh("xai", "grok-4.7-build-fast"));

        write_cached_upstream_model_metadata("xai", "grok-4.7", &source);

        assert_eq!(
            current_model_metadata("xai", "grok-4.7").as_ref(),
            Some(&source)
        );
        assert_eq!(
            current_model_metadata("xai", "grok-4.7-build-fast").as_ref(),
            Some(&doubled)
        );
        assert_eq!(
            doubled
                .cost_for_input_tokens(200_001)
                .and_then(|cost| cost.input_micros_per_m),
            Some(8_000_000)
        );
        assert!(!model_metadata_needs_refresh("xai", "grok-4.7-build-fast"));
    });
}

// Covers: inheriting openai-codex applies the built-in window override
// Owner: models.dev catalog rematch
#[test]
fn rematched_openai_codex_catalog_keeps_builtin_window() {
    let _lock = crate::provider::custom_provider_registry_test_lock();
    crate::provider::reset_custom_openai_compatible_providers_for_tests();
    crate::provider::install_custom_openai_compatible_providers([
        crate::provider::CustomProviderSpec::new("cliproxyapi", Some("openai-codex")),
    ])
    .unwrap();

    let cache = tempfile::tempdir().unwrap();
    with_models_dev_cache_dir(cache.path().to_path_buf(), || {
        write_cached_upstream_model_metadata(
            "openai-codex",
            "gpt-5.5",
            &ModelMetadata {
                advertised_context_window: Some(1_050_000),
                effective_context_window: Some(922_000),
                reasoning_metadata_complete: true,
                ..ModelMetadata::default()
            },
        );

        let metadata = current_model_metadata("cliproxyapi", "gpt-5.5").expect("rematched");
        assert_eq!(metadata.effective_context_window, Some(400_000));
    });
    crate::provider::reset_custom_openai_compatible_providers_for_tests();
}

// Covers: model-id host must apply built-in overrides for the split models.dev pair
// Owner: models.dev catalog rematch
#[test]
fn model_id_host_applies_builtin_overrides_from_split_id() {
    let _lock = crate::provider::custom_provider_registry_test_lock();
    crate::provider::reset_custom_openai_compatible_providers_for_tests();
    install_model_id_host();

    let cache = tempfile::tempdir().unwrap();
    with_models_dev_cache_dir(cache.path().to_path_buf(), || {
        write_cached_upstream_model_metadata(
            MODEL_ID_CATALOG_CACHE_PROVIDER,
            "openai-codex/gpt-5.5",
            &ModelMetadata {
                advertised_context_window: Some(1_050_000),
                effective_context_window: Some(922_000),
                reasoning_metadata_complete: true,
                ..ModelMetadata::default()
            },
        );

        let metadata =
            current_model_metadata("cliproxyapi", "openai-codex/gpt-5.5").expect("shared-tree row");
        assert_eq!(metadata.effective_context_window, Some(400_000));
    });
    crate::provider::reset_custom_openai_compatible_providers_for_tests();
}

fn install_model_id_host() {
    crate::provider::install_custom_openai_compatible_providers([
        crate::provider::CustomProviderSpec::new("cliproxyapi", None)
            .with_catalog_lookup(crate::provider::CatalogLookupMode::ModelId),
    ])
    .unwrap();
}

// Covers: catalog_mode = model-id hydrate writes one shared ExactAdvertised tree
// Owner: models.dev catalog hydrate
#[test]
fn hydrate_writes_full_tree_for_model_id_hosts() {
    let _lock = crate::provider::custom_provider_registry_test_lock();
    crate::provider::reset_custom_openai_compatible_providers_for_tests();
    install_model_id_host();

    let api = json!({
        "azure": {
            "models": {
                "gpt-4o": {
                    "name": "Azure GPT-4o",
                    "reasoning": false,
                    "limit": { "context": 128000, "output": 4096 }
                }
            }
        }
    });

    let cache = tempfile::tempdir().unwrap();
    with_models_dev_cache_dir(cache.path().to_path_buf(), || {
        assert!(hydrate_catalog_from_api(&api) >= 1);
        mark_catalog_snapshot_current_for_tests();
        let metadata =
            current_model_metadata("cliproxyapi", "azure/gpt-4o").expect("shared full-tree row");
        assert_eq!(metadata.display_name.as_deref(), Some("Azure GPT-4o"));
        assert_eq!(metadata.advertised_context_window, Some(128_000));
        // The unborrowed slug itself stays out of sqlite.
        assert!(cached_upstream_model_metadata("azure", "gpt-4o").is_none());
        assert!(
            cached_upstream_model_metadata("cliproxyapi", "azure/gpt-4o").is_none(),
            "model-id rows must not be cloned under the host name"
        );
        assert!(
            cached_upstream_model_metadata(MODEL_ID_CATALOG_CACHE_PROVIDER, "azure/gpt-4o")
                .is_some()
        );
    });
    crate::provider::reset_custom_openai_compatible_providers_for_tests();
}

// Covers: a second model-id host reuses the shared tree without a refetch
// Owner: models.dev catalog hydrate
#[test]
fn second_model_id_host_reuses_shared_full_tree() {
    let _lock = crate::provider::custom_provider_registry_test_lock();
    crate::provider::reset_custom_openai_compatible_providers_for_tests();
    install_model_id_host();

    let cache = tempfile::tempdir().unwrap();
    with_models_dev_cache_dir(cache.path().to_path_buf(), || {
        mark_catalog_snapshot_current_for_tests();
        assert!(hydrate::catalog_snapshot_is_ready());

        crate::provider::install_custom_openai_compatible_providers([
            crate::provider::CustomProviderSpec::new("cliproxyapi", None)
                .with_catalog_lookup(crate::provider::CatalogLookupMode::ModelId),
            crate::provider::CustomProviderSpec::new("gateway-two", None)
                .with_catalog_lookup(crate::provider::CatalogLookupMode::ModelId),
        ])
        .unwrap();
        assert!(
            hydrate::catalog_snapshot_is_ready(),
            "a second model-id host must reuse the shared ExactAdvertised tree"
        );
    });
    crate::provider::reset_custom_openai_compatible_providers_for_tests();
}

// Covers: model-id lookup of a built-in slug uses advertised catalog levels
// Owner: models.dev catalog rematch
#[test]
fn model_id_host_keeps_advertised_levels_for_builtin_slugs() {
    let _lock = crate::provider::custom_provider_registry_test_lock();
    crate::provider::reset_custom_openai_compatible_providers_for_tests();
    install_model_id_host();

    let api = json!({
        "anthropic": {
            "models": {
                "claude-fable-5": {
                    "name": "Claude Fable 5",
                    "reasoning": true,
                    "reasoning_options": [
                        {"type": "effort", "values": ["low", "medium", "high", "max"]}
                    ],
                    "limit": { "context": 200000, "output": 64000 }
                }
            }
        }
    });

    let cache = tempfile::tempdir().unwrap();
    with_models_dev_cache_dir(cache.path().to_path_buf(), || {
        assert!(hydrate_catalog_from_api(&api) >= 1);
        mark_catalog_snapshot_current_for_tests();

        // The host reads the shared ExactAdvertised tree with the unsplit id.
        // Splitting would instead hit built-in Anthropic extract, whose Unknown
        // policy does not expose advertised levels.
        let metadata = current_model_metadata("cliproxyapi", "anthropic/claude-fable-5")
            .expect("shared-tree row for a built-in slug");
        assert_eq!(
            metadata.supported_reasoning_levels,
            Some(vec![
                ReasoningLevel::Low,
                ReasoningLevel::Medium,
                ReasoningLevel::High,
                ReasoningLevel::Max,
            ])
        );
        assert!(metadata.reasoning_capabilities_known);

        // Built-in Anthropic extract stays on its own policy: known stays false.
        let builtin = current_model_metadata("anthropic", "claude-fable-5")
            .expect("built-in anthropic extract row");
        assert!(!builtin.reasoning_capabilities_known);
    });
    crate::provider::reset_custom_openai_compatible_providers_for_tests();
}

// Covers: model-id lookup reads the shared tree; bare ids miss with a diagnostic
// Owner: models.dev catalog rematch
#[test]
fn custom_host_model_id_lookup_reads_unsplit_ids_and_misses_bare_ids() {
    let _lock = crate::provider::custom_provider_registry_test_lock();
    crate::provider::reset_custom_openai_compatible_providers_for_tests();
    install_model_id_host();

    let cache = tempfile::tempdir().unwrap();
    with_models_dev_cache_dir(cache.path().to_path_buf(), || {
        write_cached_upstream_model_metadata(
            MODEL_ID_CATALOG_CACHE_PROVIDER,
            "foo/bar/baz",
            &ModelMetadata {
                display_name: Some("Foo Bar Baz".into()),
                advertised_context_window: Some(32_000),
                reasoning_metadata_complete: true,
                ..ModelMetadata::default()
            },
        );
        mark_catalog_snapshot_current_for_tests();
        let metadata =
            current_model_metadata("cliproxyapi", "foo/bar/baz").expect("shared-tree row");
        assert_eq!(metadata.display_name.as_deref(), Some("Foo Bar Baz"));
        assert!(current_model_metadata("cliproxyapi", "gpt-5.6-sol").is_none());
        assert_eq!(
            custom_model_id_catalog_miss("cliproxyapi", "gpt-5.6-sol"),
            Some(CatalogLookupMiss::BareModelId)
        );
        assert_eq!(
            custom_model_id_catalog_miss("cliproxyapi", "foo/bar/baz"),
            None
        );
        assert_eq!(
            custom_model_id_catalog_miss("cliproxyapi", "missing/model"),
            Some(CatalogLookupMiss::MissingRow {
                source_provider: "missing".into(),
                source_model: "model".into(),
            })
        );
    });
    crate::provider::reset_custom_openai_compatible_providers_for_tests();
}

// Covers: installing a model-id host must refetch even when the snapshot is fresh
// Owner: models.dev catalog hydrate
#[test]
fn fresh_snapshot_is_not_ready_for_a_model_id_host() {
    let _lock = crate::provider::custom_provider_registry_test_lock();
    crate::provider::reset_custom_openai_compatible_providers_for_tests();

    let cache = tempfile::tempdir().unwrap();
    with_models_dev_cache_dir(cache.path().to_path_buf(), || {
        mark_catalog_snapshot_current_for_tests();
        assert!(
            hydrate::catalog_snapshot_is_ready(),
            "a current snapshot with no model-id hosts is ready"
        );

        install_model_id_host();
        assert!(
            !hydrate::catalog_snapshot_is_ready(),
            "a model-id host must refetch even when the snapshot is fresh"
        );

        mark_catalog_snapshot_current_for_tests();
        assert!(
            hydrate::catalog_snapshot_is_ready(),
            "recording extra catalog docs must restore readiness"
        );
    });
    crate::provider::reset_custom_openai_compatible_providers_for_tests();
}

// Covers: invalidate must reset borrowed_slugs and drop a current snapshot
// Owner: models.dev catalog hydrate
#[test]
fn invalidate_catalog_snapshot_clears_stored_extra_docs() {
    let _lock = crate::provider::custom_provider_registry_test_lock();
    crate::provider::reset_custom_openai_compatible_providers_for_tests();
    install_model_id_host();

    let cache = tempfile::tempdir().unwrap();
    with_models_dev_cache_dir(cache.path().to_path_buf(), || {
        mark_catalog_snapshot_current_for_tests();
        assert!(
            hydrate::catalog_snapshot_is_ready(),
            "a marked snapshot must be ready before invalidate"
        );
        let sqlite = cache
            .path()
            .join("models.dev")
            .join("models-dev-metadata.sqlite3");
        let connection = rusqlite::Connection::open(&sqlite).unwrap();
        let stored: String = connection
            .query_row(
                "select borrowed_slugs from catalog_snapshot where id = 1",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(stored, "*");

        hydrate::invalidate_catalog_snapshot();
        let stored: String = connection
            .query_row(
                "select borrowed_slugs from catalog_snapshot where id = 1",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(stored, "");
        let updated_at: i64 = connection
            .query_row(
                "select updated_at from catalog_snapshot where id = 1",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(updated_at, 0);
        assert!(!hydrate::catalog_snapshot_is_ready());
    });
    crate::provider::reset_custom_openai_compatible_providers_for_tests();
}

/// `api.json` where `alibaba` (DashScope) does not serve the canonical
/// `alibaba/qwen3.8-flash-next`; only a reseller does, under its own slug.
fn api_without_lab_slug_row() -> Value {
    json!({
        "alibaba": {
            "models": {
                "qwen-shared": {
                    "name": "Qwen Shared (DashScope)",
                    "reasoning": true,
                    "reasoning_options": [
                        {"type": "effort", "values": ["low", "high"]}
                    ],
                    "limit": { "context": 131072, "output": 8192 },
                    "cost": { "input": 1, "output": 2 },
                    "modalities": { "input": ["text"] }
                },
                "qwen-incomplete": {
                    "name": "Qwen Incomplete (DashScope)",
                    "reasoning": true,
                    "limit": { "context": 65536 }
                }
            }
        },
        "cortecs": {
            "models": {
                "qwen3.8-flash-next": {
                    "name": "Qwen3.8 Flash Next (Cortecs)",
                    "reasoning": true,
                    "reasoning_options": [{"type": "effort", "values": ["high"]}],
                    "limit": { "context": 200000, "output": 32000 },
                    "cost": { "input": 0.3, "output": 1.2 }
                }
            }
        }
    })
}

/// `models.json`: provider-agnostic facts keyed by lab id, with no prices
/// and no `reasoning_options`.
fn canonical_models() -> Value {
    json!({
        "alibaba/qwen3.8-flash-next": {
            "id": "alibaba/qwen3.8-flash-next",
            "name": "Qwen3.8 Flash Next",
            "reasoning": true,
            "tool_call": true,
            "modalities": { "input": ["text", "image", "video"], "output": ["text"] },
            "limit": { "context": 262144, "output": 131072 },
            "benchmarks": [{ "name": "GPQA Diamond", "score": 91.7 }]
        },
        "acme/plain-instruct": {
            "name": "Plain Instruct",
            "reasoning": false,
            "modalities": { "input": ["text"] },
            "limit": { "context": 32768, "output": 4096 }
        },
        "alibaba/qwen-incomplete": {
            "name": "Qwen Incomplete",
            "reasoning": true,
            "limit": { "context": 1000000 }
        },
        "alibaba/qwen-shared": {
            "name": "Qwen Shared",
            "reasoning": true,
            "modalities": { "input": ["text", "image"] },
            "limit": { "context": 1000000, "output": 65536 }
        }
    })
}

// Covers: a model-id host whose lab id has no api.json provider-tree row
// reads the canonical models.json row: limits, name, and image input fill,
// reasoning stays unknown (no effort values), and no price is invented
// Owner: models.dev catalog hydrate
#[test]
fn model_id_host_falls_back_to_canonical_row() {
    let _lock = crate::provider::custom_provider_registry_test_lock();
    crate::provider::reset_custom_openai_compatible_providers_for_tests();
    install_model_id_host();

    let cache = tempfile::tempdir().unwrap();
    with_models_dev_cache_dir(cache.path().to_path_buf(), || {
        assert!(
            hydrate_catalog_with_canonical(&api_without_lab_slug_row(), &canonical_models()) > 0
        );
        mark_catalog_snapshot_current_for_tests();

        let model = "alibaba/qwen3.8-flash-next";
        assert_eq!(
            current_model_metadata("cliproxyapi", model),
            Some(ModelMetadata {
                display_name: Some("Qwen3.8 Flash Next".into()),
                advertised_context_window: Some(262_144),
                effective_context_window: Some(262_144),
                max_output_tokens: Some(131_072),
                reasoning_metadata_complete: true,
                image_input: ImageInput::Supported,
                ..ModelMetadata::default()
            })
        );
        assert_eq!(
            known_reasoning_capabilities("cliproxyapi", model),
            ReasoningCapabilities::Unknown
        );
        assert_eq!(custom_model_id_catalog_miss("cliproxyapi", model), None);

        // `reasoning: false` is exact even without options.
        assert_eq!(
            known_reasoning_capabilities("cliproxyapi", "acme/plain-instruct"),
            ReasoningCapabilities::NotConfigurable
        );
        assert_eq!(
            cached_model_metadata("cliproxyapi", "acme/plain-instruct")
                .map(|metadata| metadata.image_input),
            Some(ImageInput::Unsupported)
        );

        // Absent from both documents: the miss notice still fires.
        assert_eq!(
            custom_model_id_catalog_miss("cliproxyapi", "alibaba/qwen-absent"),
            Some(CatalogLookupMiss::MissingRow {
                source_provider: "alibaba".into(),
                source_model: "qwen-absent".into(),
            })
        );
    });
    crate::provider::reset_custom_openai_compatible_providers_for_tests();
}

// Covers: an id api.json publishes never takes the canonical row: an exact
// tree row keeps host prices and effort levels, an incomplete one stays absent
// Owner: models.dev catalog hydrate
#[test]
fn provider_tree_row_wins_over_canonical_row() {
    let _lock = crate::provider::custom_provider_registry_test_lock();
    crate::provider::reset_custom_openai_compatible_providers_for_tests();
    install_model_id_host();

    let cache = tempfile::tempdir().unwrap();
    with_models_dev_cache_dir(cache.path().to_path_buf(), || {
        assert!(
            hydrate_catalog_with_canonical(&api_without_lab_slug_row(), &canonical_models()) > 0
        );
        mark_catalog_snapshot_current_for_tests();

        let model = "alibaba/qwen-shared";
        assert_eq!(
            current_model_metadata("cliproxyapi", model),
            Some(ModelMetadata {
                display_name: Some("Qwen Shared (DashScope)".into()),
                advertised_context_window: Some(131_072),
                effective_context_window: Some(131_072),
                max_output_tokens: Some(8_192),
                cost_default: Some(ModelCost {
                    input_micros_per_m: Some(1_000_000),
                    output_micros_per_m: Some(2_000_000),
                    ..ModelCost::default()
                }),
                supported_reasoning_levels: Some(vec![ReasoningLevel::Low, ReasoningLevel::High]),
                reasoning_capabilities_known: true,
                reasoning_metadata_complete: true,
                image_input: ImageInput::Unsupported,
                ..ModelMetadata::default()
            })
        );

        // A published but incomplete api.json row keeps base behavior (no
        // row) rather than taking the canonical lab limits for this host.
        assert_eq!(
            current_model_metadata("cliproxyapi", "alibaba/qwen-incomplete"),
            None
        );
    });
    crate::provider::reset_custom_openai_compatible_providers_for_tests();
}

// Covers: an opportunistic API-only hydrate that waited on the lock while the
// first model-id host was interned must not mark canonical coverage current
// Owner: models.dev catalog hydrate
#[test]
fn opportunistic_hydrate_rechecks_model_id_hosts_under_lock() {
    use futures_util::FutureExt;

    let _lock = crate::provider::custom_provider_registry_test_lock();
    crate::provider::reset_custom_openai_compatible_providers_for_tests();

    let cache = tempfile::tempdir().unwrap();
    with_models_dev_cache_dir(cache.path().to_path_buf(), || {
        let api = catalog(&api_without_lab_slug_row());
        let held = hydrate::catalog_hydrate_lock_for_parent()
            .try_lock()
            .unwrap();
        let mut hydrate = Box::pin(hydrate::hydrate_from_fetched_api(&api));
        assert!(
            (&mut hydrate).now_or_never().is_none(),
            "hydrate must wait on the held lock"
        );

        install_model_id_host();
        drop(held);
        assert!((&mut hydrate).now_or_never().is_some());

        assert!(!hydrate::catalog_snapshot_is_ready());
    });
    crate::provider::reset_custom_openai_compatible_providers_for_tests();
}

// Covers: old complete cache rows must refresh to recover toggle provenance.
// Owner: models.dev cache migration
#[test]
fn pre_toggle_cache_rows_rehydrate_with_control_provenance() {
    let cache = tempfile::tempdir().unwrap();
    with_models_dev_cache_dir(cache.path().to_path_buf(), || {
        let api = json!({"opencode-go": {"models": {"qwen3.7-max": {
            "reasoning": true, "reasoning_options": [{"type": "toggle"}]
        }}}});
        cache_catalog_for_tests(&api);
        with_models_dev_cache(|connection| {
            connection.execute(
                "update model_metadata set cache_version = 12,
             metadata_json = json_remove(metadata_json, '$.reasoning_control')",
                [],
            )
        })
        .unwrap()
        .unwrap();
        assert!(model_metadata_needs_refresh("opencode-go", "qwen3.7-max"));
        assert_eq!(current_model_metadata("opencode-go", "qwen3.7-max"), None);

        cache_catalog_for_tests(&api);
        let metadata = current_model_metadata("opencode-go", "qwen3.7-max").unwrap();
        assert_eq!(
            (
                metadata.reasoning_control,
                metadata.supported_reasoning_levels
            ),
            (
                ReasoningControl::Toggle,
                Some(vec![ReasoningLevel::Off, ReasoningLevel::Max])
            )
        );
        assert!(!model_metadata_needs_refresh("opencode-go", "qwen3.7-max"));
    });
}

// Covers: a reseller or stale lab match must not supply a proxy model's price or name.
// Owner: models.dev snapshot resolution
#[test]
fn cliproxyapi_requires_an_exact_pair_or_unique_canonical_model() {
    use crate::model::display_name::model_display_name;
    let _lock = crate::provider::custom_provider_registry_test_lock();
    crate::provider::reset_custom_openai_compatible_providers_for_tests();
    let profile = crate::provider::CliProxyApi {
        base_url: &"https://proxy.example/v1".parse().unwrap(),
        api: crate::provider::OpenAiCompatibleApi::Responses,
    };
    let api = json!({
        "openai": {"models": {"gpt-test": {"name":"Direct", "reasoning":false, "cost":{"input":1.5}}}},
        "google": {"models": {"gemini-2.5-pro": {
            "name":"Gemini", "reasoning":true, "reasoning_options":[{"type":"budget_tokens"}],
            "limit":{"context":1000000}, "modalities":{"input":["text","image"]}, "cost":{"input":1.25}
        }}},
        "market": {"models": {
            "gpt-test": {"name":"Resold", "reasoning":false, "cost":{"input":9}},
            "solo": {"reasoning":false},
            "openai/gpt-test": {"name":"Nested", "reasoning":false}
        }}
    });
    let mut canonical = json!({
        "openai/gpt-test": {"name":"Lab"},
        "google/gemini-2.5-pro": {"name":"Canonical"},
        "alibaba/qwen-test": {"name":"Qwen", "limit":{"context":262144}}
    });
    let cache = tempfile::tempdir().unwrap();
    with_models_dev_cache_dir(cache.path().to_path_buf(), || {
        let provider = "cliproxyapi";
        let _scope = crate::provider::CustomProviderThreadScope::enter(
            profile.intern_with(std::iter::empty()).unwrap(),
        );
        assert_eq!(model_display_name(provider, "gpt-test"), None);
        hydrate_catalog_with_canonical(&api, &canonical);
        for id in [
            "gpt-test",
            "openai/gpt-test",
            "work/gpt-test",
            "work/openai/gpt-test",
        ] {
            let row = current_model_metadata(provider, id).unwrap_or_else(|| panic!("{id}"));
            assert_eq!(
                row.cost_default.unwrap().input_micros_per_m,
                Some(1_500_000)
            );
            assert_eq!(model_display_name(provider, id).as_deref(), Some("Direct"));
        }
        for id in ["gemini-2.5-pro", "google/gemini-2.5-pro"] {
            let row = current_model_metadata(provider, id).unwrap();
            assert_eq!(row.display_name.as_deref(), Some("Gemini"));
            assert_eq!(row.effective_context_window, Some(1_000_000));
            assert_eq!(row.image_input, ImageInput::Supported);
            assert_eq!(
                row.cost_default.unwrap().input_micros_per_m,
                Some(1_250_000)
            );
            assert_eq!(row.reasoning_capabilities(), ReasoningCapabilities::Unknown);
        }
        for id in ["qwen-test", "home/alibaba/qwen-test"] {
            let row = current_model_metadata(provider, id).unwrap();
            assert_eq!(
                (row.effective_context_window, row.cost_default),
                (Some(262_144), None)
            );
        }
        for (id, name) in [
            ("market/gpt-test", "Resold"),
            ("market/openai/gpt-test", "Nested"),
        ] {
            assert_eq!(model_display_name(provider, id).as_deref(), Some(name));
        }
        // Discovery ranks aliases by exact hits, not by inferred metadata.
        assert!(has_catalog_row(provider, "openai/gpt-test"));
        assert!(!has_catalog_row(provider, "work/gpt-test"));
        for id in [
            "solo",
            "work/solo",
            "team/model",
            "GPT-test",
            "work/market/gpt-test",
            "work/wrong/gpt-test",
            "work/home/openai/gpt-test",
            "/gpt-test",
            "work//gpt-test",
            "work/ gpt-test",
            "work/gpt-test/",
        ] {
            assert_eq!(cached_model_metadata(provider, id), None, "{id}");
        }
        assert_eq!(hydrate_catalog_from_api(&json!({})), 0);
        assert!(current_model_metadata(provider, "gpt-test").is_some());
        canonical["another/gpt-test"] = json!({"name":"Different"});
        hydrate_catalog_with_canonical(&api, &canonical);
        assert_eq!(cached_model_metadata(provider, "gpt-test"), None);
        assert_eq!(cached_model_metadata(provider, "work/gpt-test"), None);
        assert_eq!(model_display_name(provider, "gpt-test"), None);
        with_provider_models_cache_dir_for_tests(cache.path().to_path_buf(), || {
            provider_models::replace_cached_aliased_provider_models_for_tests(
                provider_models::cache_key(provider),
                &[("openai/gpt-test", "Direct", &["gpt-test"])],
            )
            .unwrap();
            assert_eq!(
                provider_models::canonical_model_for_alias(provider, "gpt-test").as_deref(),
                Some("openai/gpt-test")
            );
            assert_eq!(cached_model_metadata(provider, "gpt-test"), None);
        });
        assert_eq!(
            model_display_name(provider, "openai/gpt-test").as_deref(),
            Some("Direct")
        );
    });
    crate::provider::reset_custom_openai_compatible_providers_for_tests();
}

// Covers: an absent row loses context and pricing, but a permanent override
// would keep charging beta rates after models.dev publishes the model.
// Owner: models.dev metadata resolution.
#[test]
fn grok_5_beta_uses_promotional_tiers_only_until_catalog_publication() {
    let cache = tempfile::tempdir().unwrap();
    with_models_dev_cache_dir(cache.path().to_path_buf(), || {
        let model = "grok-5-beta";
        let metadata = cached_model_metadata("xai", model).unwrap();
        assert_eq!(metadata.display_context_window(), Some(576_000));
        assert_eq!(metadata.max_output_tokens, Some(128_000));
        assert_eq!(metadata.image_input, ImageInput::Supported);
        assert_eq!(
            metadata.reasoning_capabilities(),
            ReasoningCapabilities::Levels(ReasoningLevelSet::new(vec![
                ReasoningLevel::Low,
                ReasoningLevel::Medium,
                ReasoningLevel::High,
                ReasoningLevel::Max,
            ]))
        );
        for (prompt, scale) in [(255_999, 1), (256_000, 2)] {
            assert_eq!(
                metadata.cost_for_input_tokens(prompt),
                Some(ModelCost {
                    input_micros_per_m: Some(scale * 1_000_000),
                    cache_read_micros_per_m: Some(scale * 100_000),
                    output_micros_per_m: Some(scale * 3_000_000),
                    cache_write_micros_per_m: None,
                })
            );
        }
        for (provider, id) in [("xai", model), ("proxy", "xai/grok-5-beta")] {
            let prices = CachedPrices::open().unwrap();
            assert_eq!(prices.lookup(provider, id).as_ref(), Some(&metadata));
        }
        let published = ModelMetadata {
            advertised_context_window: Some(600_000),
            reasoning_metadata_complete: true,
            ..ModelMetadata::default()
        };
        write_cached_upstream_model_metadata("xai", model, &published);
        assert_eq!(current_model_metadata("xai", model), Some(published));
    });
}
