use pretty_assertions::assert_eq;
use std::sync::LazyLock;

use super::*;

fn default_keybindings() -> &'static rho_sessions::keybindings::Keybindings {
    static KEYS: LazyLock<rho_sessions::keybindings::Keybindings> =
        LazyLock::new(rho_sessions::keybindings::Keybindings::default);
    &KEYS
}

fn inputs(
    current: InternalAgentSelection,
    fallback: FallbackModelRow,
    claude_code: ClaudeCodeRows,
) -> InternalAgentPickerInputs<'static> {
    InternalAgentPickerInputs {
        agent_id: "advisor",
        current,
        fallback,
        claude_code,
        favorite_models: &[],
        available_auths: &[],
        scope: ModelPickerScope::All,
        keybindings: default_keybindings(),
    }
}

fn labels(picker: &UiPicker) -> Vec<&str> {
    picker
        .items
        .iter()
        .map(|item| item.label.as_str())
        .collect()
}

fn selected_label(picker: &UiPicker) -> &str {
    picker.items[picker.selected].label.as_str()
}

// Covers: the picker must open on the row that is actually configured, so a
// user does not overwrite a delegating advisor by pressing Enter. A selection
// with no row at all - a Rho model the catalog cannot offer - must fall back to
// the first row rather than point at an unrelated one.
// Owner: internal agent model picker
#[test]
fn the_picker_opens_on_the_configured_row() {
    let cases = [
        (
            InternalAgentSelection::ClaudeCode {
                model: Some("sonnet".into()),
            },
            FallbackModelRow::Omitted,
            "claude-code/sonnet",
        ),
        (
            InternalAgentSelection::ClaudeCode { model: None },
            FallbackModelRow::Omitted,
            "claude-code/default",
        ),
        (
            InternalAgentSelection::ClaudeCode {
                model: Some("claude-opus-4-6".into()),
            },
            FallbackModelRow::Omitted,
            "claude-code/claude-opus-4-6",
        ),
        (
            InternalAgentSelection::Unset,
            FallbackModelRow::Conversation { selected: true },
            USE_CONVERSATION_MODEL,
        ),
        (
            InternalAgentSelection::RhoModel {
                provider: "anthropic".into(),
                model: "claude-fable-5".into(),
            },
            FallbackModelRow::Omitted,
            "claude-code/default",
        ),
        // A plugin agent with no override opens on its default row, not on
        // the catalog row of the same model, so Enter writes no override.
        (
            InternalAgentSelection::RhoModel {
                provider: "anthropic".into(),
                model: "claude-fable-5".into(),
            },
            FallbackModelRow::AgentDefault {
                model: "anthropic/claude-fable-5".into(),
                selected: true,
            },
            "Use agent default",
        ),
    ];

    for (current, fallback, expected) in cases {
        let picker =
            internal_agent_model_picker(inputs(current.clone(), fallback, ClaudeCodeRows::Offered));
        assert_eq!(selected_label(&picker), expected, "{current:?}");
    }
}

// Covers: a selected row has to route to the right runtime; a Claude row must
// never be resolved against the Rho catalog and the reverse. Claude Code rows
// are the only way to select the delegated runtime, so they must stay out when
// the agent cannot delegate.
// Owner: internal agent model picker
#[test]
fn each_row_value_routes_to_its_runtime() {
    let picker = internal_agent_model_picker(inputs(
        InternalAgentSelection::Unset,
        FallbackModelRow::Conversation { selected: true },
        ClaudeCodeRows::Offered,
    ));
    let rows = picker
        .items
        .iter()
        .map(|item| parse_internal_agent_model_row(&item.value))
        .collect::<Vec<_>>();

    let expected_rows = std::iter::once(InternalAgentModelRow::ClearOverride)
        .chain(std::iter::once(InternalAgentModelRow::ClaudeCode {
            model: None,
        }))
        .chain(
            rho_other_agents::claude_runtime::models::CLAUDE_MODEL_ALIASES
                .iter()
                .map(|alias| InternalAgentModelRow::ClaudeCode {
                    model: Some(alias.name.into()),
                }),
        )
        .collect::<Vec<_>>();
    assert_eq!(rows, expected_rows);
    assert_eq!(
        parse_internal_agent_model_row("anthropic/claude-fable-5"),
        InternalAgentModelRow::RhoModel("anthropic/claude-fable-5".into())
    );

    let omitted = internal_agent_model_picker(inputs(
        InternalAgentSelection::Unset,
        FallbackModelRow::Omitted,
        ClaudeCodeRows::Omitted,
    ));
    assert_eq!(labels(&omitted), Vec::<&str>::new());
}

// Covers: the pinned scope is only usable when a pin has auth, and asking for
// all must never be upgraded to pinned.
// Owner: model picker scope
#[test]
fn pinned_scope_degrades_to_all_without_a_usable_pin() {
    let cases = [
        (ModelPickerScope::Pinned, vec![], vec!["api-key"]),
        (ModelPickerScope::Pinned, vec!["openai/gpt-5.5"], vec![]),
        (
            ModelPickerScope::All,
            vec!["xai/grok-4.6"],
            vec!["xai-api-key"],
        ),
    ];
    for (scope, pins, auths) in cases {
        let pins = pins.iter().map(|pin| pin.to_string()).collect::<Vec<_>>();
        let auths = auths
            .iter()
            .map(|auth| auth.to_string())
            .collect::<Vec<_>>();
        assert_eq!(
            effective_model_picker_scope(scope, &pins, &auths),
            ModelPickerScope::All,
            "{scope:?} {pins:?} {auths:?}"
        );
    }

    assert_eq!(
        effective_model_picker_scope(
            ModelPickerScope::Pinned,
            &["xai/grok-4.6".into()],
            &["xai-api-key".into()]
        ),
        ModelPickerScope::Pinned
    );
}

// Covers: the pinned list must hide unpinned catalogue rows so /model can
// stay short; empty pins must keep the full authenticated catalogue.
// Owner: model picker scope
#[test]
fn pinned_scope_lists_only_usable_pins() {
    let mut runtime = crate::tui::tests::test_bootstrap().runtime;
    runtime.provider = "xai".into();
    runtime.model = "grok-4.6".into();
    runtime.auth = "xai-api-key".into();
    runtime.favorite_models = vec!["xai/grok-4.6".into()];
    let auths = vec!["xai-api-key".into()];
    let pinned = model_picker(&runtime, &auths, ModelPickerScope::Pinned);
    assert_eq!(
        pinned
            .items
            .iter()
            .map(|item| item.value.as_str())
            .collect::<Vec<_>>(),
        vec!["xai/grok-4.6"]
    );

    runtime.favorite_models.clear();
    let all = model_picker(&runtime, &auths, ModelPickerScope::Pinned);
    assert_eq!(
        all.items
            .iter()
            .map(|item| item.value.as_str())
            .collect::<Vec<_>>(),
        catalog::available_models_for_auths(&auths)
            .iter()
            .map(|entry| rho_providers::provider::model_reference(&entry.provider, &entry.model))
            .collect::<Vec<_>>(),
        "empty pins should keep the whole authenticated catalogue"
    );
}

// Covers: the screen picker opens on the configured row, and that row's value
// routes back to the same choice, so Enter on an open picker keeps the screen
// as it was: the classifier row clears the entry, a decision row stays a
// decision model, and a text row is a catalog reference. A configured model
// that is not listed still gets its own row rather than falling back to the
// classifier row, which would clear the entry.
// Owner: permission screen model picker
#[test]
fn screen_picker_opens_on_the_configured_row_and_routes_it_back() {
    let available_auths = ["xai-api-key".to_string()];
    let cases = [
        (
            ScreenSelection::Classifier,
            InternalAgentModelRow::ClearOverride,
        ),
        // Not listed: the host listed nothing or is logged out.
        (
            ScreenSelection::Decision {
                provider: "ollama".into(),
                model: "clef-flash:latest".into(),
            },
            InternalAgentModelRow::Decision {
                provider: "ollama".into(),
                model: "clef-flash:latest".into(),
            },
        ),
        // Not listed: gone from the catalog.
        (
            ScreenSelection::Text {
                provider: "xai".into(),
                model: "grok-retired".into(),
            },
            InternalAgentModelRow::RhoModel("xai/grok-retired".into()),
        ),
        (
            ScreenSelection::Decision {
                provider: "typesafe".into(),
                model: "jev-preview".into(),
            },
            InternalAgentModelRow::Decision {
                provider: "typesafe".into(),
                model: "jev-preview".into(),
            },
        ),
        (
            ScreenSelection::Text {
                provider: "xai".into(),
                model: "grok-4.6".into(),
            },
            InternalAgentModelRow::RhoModel("xai/grok-4.6".into()),
        ),
    ];
    for (current, expected) in cases {
        let picker = screen_model_picker(ScreenPickerInputs {
            current: current.clone(),
            classifier: Some("openai/gpt-5.5".into()),
            decision_models: vec![
                ("ollama".into(), "clef:latest".into()),
                ("typesafe".into(), "jev-latest".into()),
                ("typesafe".into(), "jev-preview".into()),
            ],
            favorite_models: &[],
            available_auths: &available_auths,
            scope: ModelPickerScope::All,
            keybindings: default_keybindings(),
        });

        let row = parse_internal_agent_model_row(&picker.items[picker.selected].value);

        assert_eq!(row, expected, "{current:?}");
    }
}

// Covers: an internal agent or the permission screen configured with an
// alias (`mistral-small-latest`) opens on the row its model is listed under,
// which keeps the alias, so Enter leaves the configuration as written; the
// screen picker adds no second "not listed" row for it (#1945).
// Owner: internal agent and permission screen model pickers
#[test]
fn a_configured_alias_opens_on_its_listed_row() {
    use rho_providers::model::provider_models::{
        replace_cached_aliased_provider_models_for_tests, with_provider_models_cache_dir_for_tests,
    };

    let available_auths = ["mistral-api-key".to_string()];
    let cache = tempfile::tempdir().unwrap();
    let (agent, screen) = with_provider_models_cache_dir_for_tests(cache.path().into(), || {
        replace_cached_aliased_provider_models_for_tests(
            "mistral",
            &[
                ("mistral-medium-2604", "Mistral Medium", &[]),
                (
                    "mistral-small-2603",
                    "Mistral Small 4",
                    &["mistral-small-latest"],
                ),
            ],
        )
        .unwrap();
        let agent = internal_agent_model_picker(InternalAgentPickerInputs {
            available_auths: &available_auths,
            ..inputs(
                InternalAgentSelection::RhoModel {
                    provider: "mistral".into(),
                    model: "mistral-small-latest".into(),
                },
                FallbackModelRow::Conversation { selected: false },
                ClaudeCodeRows::Omitted,
            )
        });
        let screen = screen_model_picker(ScreenPickerInputs {
            current: ScreenSelection::Text {
                provider: "mistral".into(),
                model: "mistral-small-latest".into(),
            },
            classifier: None,
            decision_models: Vec::new(),
            favorite_models: &[],
            available_auths: &available_auths,
            scope: ModelPickerScope::All,
            keybindings: default_keybindings(),
        });
        (agent, screen)
    });

    let shape = |picker: &UiPicker| {
        let values: Vec<_> = picker.items.iter().map(|item| item.value.clone()).collect();
        (values, picker.items[picker.selected].value.clone())
    };
    assert_eq!(
        [shape(&agent), shape(&screen)],
        [
            (
                vec![
                    CLEAR_MODEL_OVERRIDE.to_string(),
                    "mistral/mistral-medium-2604".into(),
                    "mistral/mistral-small-latest".into(),
                ],
                "mistral/mistral-small-latest".into(),
            ),
            (
                vec![
                    CLEAR_MODEL_OVERRIDE.to_string(),
                    "mistral/mistral-medium-2604".into(),
                    "mistral/mistral-small-latest".into(),
                ],
                "mistral/mistral-small-latest".into(),
            ),
        ]
    );
}

// Covers: a model of a preview runtime (Devin's) says so in its row's badge,
// beside pinned and selected, and no other row does.
// Owner: model catalog picker
#[test]
fn a_preview_runtimes_models_are_marked_preview() {
    let entry = |provider: &str, model: &str| catalog::ModelCatalogEntry {
        provider: provider.into(),
        model: model.into(),
        display_name: model.into(),
        auth_modes: Vec::new(),
    };
    let picker = catalog_picker(
        "model",
        CurrentModel {
            provider: "devin",
            model: "devin-swe21-low",
            badge: "current",
        },
        &["anthropic/claude-fable-5".to_owned()],
        vec![
            entry("anthropic", "claude-fable-5"),
            entry("anthropic", "claude-opus-5"),
            entry("devin", "devin-swe21-low"),
            entry("devin", "devin-2-5"),
        ],
        ModelPickerScope::All,
        default_keybindings(),
    );
    let badges = picker
        .items
        .iter()
        .map(|item| {
            let badge = item.badge.as_ref();
            (
                item.value.as_str(),
                badge.map(|badge| (badge.text.as_str(), badge.tone)),
            )
        })
        .collect::<Vec<_>>();

    assert_eq!(
        badges,
        vec![
            (
                "anthropic/claude-fable-5",
                Some(("pinned", PickerBadgeTone::Favorite))
            ),
            ("anthropic/claude-opus-5", None),
            (
                "devin/devin-swe21-low",
                Some(("current, preview", PickerBadgeTone::Selected))
            ),
            (
                "devin/devin-2-5",
                Some(("preview", PickerBadgeTone::Warning))
            ),
        ]
    );
}
