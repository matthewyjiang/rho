use pretty_assertions::assert_eq;
use rho_protocol as wire;
use rho_providers::{
    model::{
        catalog::{ModelCatalogEntry, ModelSelection},
        display_name::ModelDisplayNameCacheGuard,
        models_dev::{
            with_models_dev_cache_dir_for_tests, write_cached_model_metadata_for_tests,
            ModelMetadata,
        },
        provider_models::{
            replace_cached_aliased_provider_models_for_tests,
            with_provider_models_cache_dir_for_tests,
        },
    },
    reasoning::ReasoningLevel,
};

use super::{model_options, resolve_model, AuthPick, CurrentModel, ModelRefused, OfferedModels};
use crate::app::session_options::{reasoning::reasoning_options, reasoning_to_wire};

fn entry(provider: &str, model: &str) -> ModelCatalogEntry {
    ModelCatalogEntry {
        provider: provider.into(),
        model: model.into(),
        display_name: model.into(),
        auth_modes: vec!["api-key".into()],
    }
}

fn current(provider: &str, model: &str) -> CurrentModel {
    CurrentModel {
        provider: provider.into(),
        model: model.into(),
        auth: "api-key".into(),
    }
}

fn model_ref(provider: &str, model: &str) -> wire::ModelRef {
    wire::ModelRef {
        provider: provider.into(),
        model: model.into(),
    }
}

/// A choice of `reference` (`provider/model`) labeled `label`, at every
/// reasoning level, as a model the test catalogs know no reasoning of.
fn choice(reference: &str, label: &str) -> wire::ModelChoice {
    let (provider, model) = reference.split_once('/').expect("provider/model");
    wire::ModelChoice {
        model: model_ref(provider, model),
        label: label.into(),
        reasoning: Some(ReasoningLevel::ALL.map(reasoning_to_wire).to_vec()),
    }
}

/// Runs `f` against empty catalog caches holding only the given catalog names,
/// so labels never read the developer's real models.dev snapshot.
fn with_catalog_names<T>(names: &[(&str, &str, &str)], f: impl FnOnce() -> T) -> T {
    let catalog = tempfile::tempdir().unwrap();
    let provider = tempfile::tempdir().unwrap();
    with_models_dev_cache_dir_for_tests(catalog.path().to_path_buf(), || {
        with_provider_models_cache_dir_for_tests(provider.path().to_path_buf(), || {
            let _names = ModelDisplayNameCacheGuard::new();
            for (provider_name, model, display_name) in names {
                let mut metadata = ModelMetadata::default();
                metadata.display_name = Some((*display_name).into());
                write_cached_model_metadata_for_tests(provider_name, model, &metadata);
            }
            f()
        })
    })
}

// Covers: model choices must follow TUI picker order and use short labels
// that host pickers do not truncate: the catalog name, else the bare model
// id, with the provider added only when two rows would otherwise share a
// label, and the model id when the same provider names two models alike
// Owner: session options
#[test]
fn model_options_list_favorites_first_with_short_unique_labels() {
    let names = [
        ("xai", "grok-3", "Grok 3"),
        ("openai", "gpt-5.5", "GPT-5.5"),
        ("openai-codex", "gpt-5.5", "GPT-5.5"),
        ("openai", "gpt-5.6-sol", "GPT-5.6 Sol"),
        ("openai", "gpt-5.6-sol-pro", "GPT-5.6 Sol"),
        ("xai", "grok-a", "Grok"),
        ("xai", "grok-b", "Grok"),
        ("opencode-go", "grok", "Grok"),
    ];
    let options = with_catalog_names(&names, || {
        model_options(
            Some(&current("openai", "gpt-4")),
            &["xai/grok-3".into()],
            vec![
                entry("openai", "gpt-4"),
                entry("openai", "gpt-5.5"),
                entry("openai-codex", "gpt-5.5"),
                entry("xai", "grok-3"),
                entry("openai", "gpt-5.6-sol"),
                entry("openai", "gpt-5.6-sol-pro"),
                entry("xai", "grok-a"),
                entry("xai", "grok-b"),
                entry("opencode-go", "grok"),
            ],
        )
    });

    let expected = wire::ModelOptions {
        current: model_ref("openai", "gpt-4"),
        auth: "api-key".into(),
        available: vec![
            choice("xai/grok-3", "Grok 3"),
            choice("openai/gpt-4", "gpt-4"),
            choice("openai/gpt-5.5", "GPT-5.5 (openai)"),
            choice("openai-codex/gpt-5.5", "GPT-5.5 (openai-codex)"),
            choice("openai/gpt-5.6-sol", "gpt-5.6-sol"),
            choice("openai/gpt-5.6-sol-pro", "gpt-5.6-sol-pro"),
            choice("xai/grok-a", "grok-a (xai)"),
            choice("xai/grok-b", "grok-b (xai)"),
            choice("opencode-go/grok", "Grok (opencode-go)"),
        ],
    };
    assert_eq!(options, expected);
}

// Covers: the current model must remain selectable even when it is
// off-catalog, but a draft with no model set up offers no empty row that
// setup's model step could confirm.
// Owner: session options
#[test]
fn current_model_absent_from_available_is_appended_when_it_names_one() {
    let cases = [
        (
            Some(current("custom", "local-model")),
            vec![
                choice("xai/grok-3", "grok-3"),
                choice("custom/local-model", "local-model"),
            ],
        ),
        (None, vec![choice("xai/grok-3", "grok-3")]),
    ];
    for (current, available) in cases {
        let options = with_catalog_names(&[], || {
            model_options(current.as_ref(), &[], vec![entry("xai", "grok-3")])
        });
        // The protocol sends an empty current model while none is set up.
        let (provider, model, auth) = current.as_ref().map_or(("", "", ""), |current| {
            (&*current.provider, &*current.model, &*current.auth)
        });
        assert_eq!(
            options,
            wire::ModelOptions {
                current: model_ref(provider, model),
                auth: auth.into(),
                available,
            }
        );
    }
}

// Covers: a current model set by an alias id (Mistral's default
// `mistral-medium-latest`) is offered once, in its listed row's place under
// that row's label, so a host picker marks the row and shows no second one;
// a request naming the listed id still finds that row (#1945)
// Owner: session options
#[test]
fn a_current_alias_takes_its_listed_rows_place() {
    let (options, lookups) = with_catalog_names(&[], || {
        replace_cached_aliased_provider_models_for_tests(
            "mistral",
            &[(
                "mistral-small-2603",
                "Mistral Small 4",
                &["mistral-small-latest"],
            )],
        )
        .unwrap();
        let options = model_options(
            Some(&current("mistral", "mistral-small-latest")),
            &[],
            vec![
                entry("mistral", "mistral-small-2603"),
                entry("xai", "grok-3"),
            ],
        );
        let offered = OfferedModels::new(&options);
        let found = [
            "mistral/mistral-small-2603",
            "mistral/mistral-small-latest",
            "xai/grok-3",
            "xai/mistral-small-2603",
        ]
        .map(|reference| {
            offered
                .by_reference(reference)
                .map(|choice| choice.model.clone())
        });
        let by_id = options
            .available
            .iter()
            .filter(|choice| offered.answers(choice, "mistral-small-2603"))
            .count();
        (options, (found, by_id))
    });

    assert_eq!(
        options,
        wire::ModelOptions {
            current: model_ref("mistral", "mistral-small-latest"),
            auth: "api-key".into(),
            available: vec![
                choice("mistral/mistral-small-latest", "Mistral Small 4"),
                choice("xai/grok-3", "grok-3"),
            ],
        }
    );
    assert_eq!(
        lookups,
        (
            [
                Some(model_ref("mistral", "mistral-small-latest")),
                Some(model_ref("mistral", "mistral-small-latest")),
                Some(model_ref("xai", "grok-3")),
                None,
            ],
            1
        )
    );
}

// Covers: each listed model carries the reasoning levels a session offers
// once it runs on that model, so a client can choose the level a switch
// lands on before it does: a current alias lists its own levels in its
// listed row's place, and a model whose reasoning cannot be configured
// lists none, as such a session offers no reasoning
// Owner: session options
#[test]
fn listed_models_carry_the_levels_a_session_on_them_offers() {
    use ReasoningLevel::{High, Low, Max, Medium, Off};
    let every = ReasoningLevel::ALL.to_vec();
    // Each row's model, the levels the catalog caches for it, and the level
    // a session on it runs at.
    let rows = [
        ("mistral-small-latest", Some(vec![Low, High]), High),
        ("picky", Some(vec![Medium]), Medium),
        ("fixed", Some(Vec::new()), High),
        ("unknown", None, High),
    ];
    let (listed, offered) = with_catalog_names(&[], || {
        replace_cached_aliased_provider_models_for_tests(
            "mistral",
            &[(
                "mistral-small-2603",
                "Mistral Small 4",
                &["mistral-small-latest"],
            )],
        )
        .unwrap();
        let cached = rows
            .iter()
            .map(|(model, levels, _)| (*model, levels.clone()))
            .chain([("mistral-small-2603", Some(vec![Off, Max]))]);
        for (model, levels) in cached {
            let Some(levels) = levels else { continue };
            let mut metadata = ModelMetadata::default();
            metadata.supported_reasoning_levels = Some(levels);
            metadata.reasoning_capabilities_known = true;
            write_cached_model_metadata_for_tests("mistral", model, &metadata);
        }
        let options = model_options(
            Some(&current("mistral", "mistral-small-latest")),
            &[],
            ["mistral-small-2603", "picky", "fixed", "unknown"]
                .map(|model| entry("mistral", model))
                .to_vec(),
        );
        let listed = options
            .available
            .iter()
            .map(|choice| (choice.model.model.clone(), choice.reasoning.clone()))
            .collect::<Vec<_>>();
        let offered = rows
            .iter()
            .map(|(model, _, level)| {
                let available = reasoning_options(Some(&current("mistral", model)), *level)
                    .map(|options| options.available)
                    .unwrap_or_default();
                (model.to_string(), Some(available))
            })
            .collect::<Vec<_>>();
        (listed, offered)
    });

    let wire_levels = |levels: Vec<ReasoningLevel>| {
        Some(
            levels
                .into_iter()
                .map(reasoning_to_wire)
                .collect::<Vec<_>>(),
        )
    };
    assert_eq!(
        listed,
        vec![
            (
                "mistral-small-latest".to_owned(),
                wire_levels(vec![Low, High])
            ),
            ("picky".to_owned(), wire_levels(vec![Medium])),
            ("fixed".to_owned(), wire_levels(Vec::new())),
            ("unknown".to_owned(), wire_levels(every)),
        ]
    );
    assert_eq!(offered, listed);
}

// Covers: a pick no catalog serves is refused with a message naming it, and
// the current model, even off-catalog, resolves to itself with its auth
// Owner: session options
#[test]
fn resolve_model_keeps_the_current_model_and_refuses_unknown_ones() {
    let available_auths = ["xai-api-key".to_string()];
    let refused = [
        ("no-such-provider", "no-such-model"),
        ("xai", "no-such-model"),
    ]
    .map(|(provider, model)| {
        resolve_model(
            provider,
            model,
            Some(&current("xai", "grok-3")),
            AuthPick::AnyOf(&available_auths),
        )
    });
    let kept = resolve_model(
        "custom",
        "local-model",
        Some(&current("custom", "local-model")),
        AuthPick::AnyOf(&available_auths),
    );

    assert_eq!(
        refused,
        [
            Err(ModelRefused(
                "unknown provider 'no-such-provider' for model value \
                 'no-such-provider/no-such-model'"
                    .into()
            )),
            Err(ModelRefused(
                "model 'no-such-model' is not available for provider 'xai' (value \
                 'xai/no-such-model'). Choose a model from the provider allowlist."
                    .into()
            )),
        ]
    );
    assert_eq!(
        kept,
        Ok(ModelSelection {
            provider: "custom".into(),
            model: "local-model".into(),
            auth: "api-key".into(),
            from_catalog: false,
        })
    );
}

// Covers: a pick that names its auth runs on that auth, for another model
// and for the current one, and is refused when the model's provider does
// not take it, rather than run on the provider's default.
// Owner: session options
#[test]
fn a_pick_that_names_its_auth_runs_on_it_or_is_refused() {
    let on_key = CurrentModel {
        provider: "xai".into(),
        model: "grok-4.7".into(),
        auth: "xai-api-key".into(),
    };
    let picks = [
        ("xai", "grok-4.6", "xai-oauth"),
        ("xai", "grok-4.7", "xai-oauth"),
        ("xai", "grok-4.7", "xai-api-key"),
        ("xai", "grok-4.7", "codex"),
    ]
    .map(|(provider, model, auth)| {
        resolve_model(provider, model, Some(&on_key), AuthPick::Named(auth))
            .map(|selection| selection.auth)
    });

    assert_eq!(
        picks,
        [
            Ok("xai-oauth".to_owned()),
            Ok("xai-oauth".to_owned()),
            Ok("xai-api-key".to_owned()),
            Err(ModelRefused(
                "model 'xai/grok-4.7' does not run on auth 'codex'".into()
            )),
        ]
    );
}
