use super::{PickerBadge, PickerBadgeTone, PickerItem, PickerKeyHints, RuntimeModelView, UiPicker};
use rho_other_agents::claude_runtime::models::{self as claude_models, CLAUDE_CLI_RUNTIME_KEY};
use rho_providers::model::{catalog, favorites};
use rho_sessions::keybindings::Keybindings;

/// Which models a conversation or internal-agent picker lists.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum ModelPickerScope {
    #[default]
    All,
    Pinned,
}

impl ModelPickerScope {
    pub(super) fn other(self) -> Self {
        match self {
            Self::All => Self::Pinned,
            Self::Pinned => Self::All,
        }
    }

    fn title_suffix(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Pinned => "pinned",
        }
    }

    pub(super) fn status_label(self) -> &'static str {
        match self {
            Self::All => "all models",
            Self::Pinned => "pinned models",
        }
    }
}

/// The scope a picker can actually show: `Pinned` degrades to `All` when no
/// pin has auth.
///
/// This is the single place that decides whether the pinned view is usable.
/// Callers pass the result down; nothing re-derives it.
pub(super) fn effective_model_picker_scope(
    scope: ModelPickerScope,
    favorite_models: &[String],
    available_auths: &[String],
) -> ModelPickerScope {
    if scope == ModelPickerScope::All {
        return ModelPickerScope::All;
    }
    resolve_scope(
        scope,
        &favorites::normalized_favorite_models(favorite_models),
        &catalog::available_models_for_auths(available_auths),
    )
}

/// [`effective_model_picker_scope`] for callers that already normalized.
fn resolve_scope(
    scope: ModelPickerScope,
    favorites: &[favorites::FavoriteModel],
    available: &[catalog::ModelCatalogEntry],
) -> ModelPickerScope {
    if scope == ModelPickerScope::Pinned
        && !favorites::available_favorites(favorites, available).is_empty()
    {
        ModelPickerScope::Pinned
    } else {
        ModelPickerScope::All
    }
}

pub(super) fn model_picker(
    info: &RuntimeModelView,
    available_auths: &[String],
    scope: ModelPickerScope,
) -> UiPicker {
    conversation_model_catalog(info, available_auths, scope).into_models()
}

pub(super) fn conversation_model_catalog(
    info: &RuntimeModelView,
    available_auths: &[String],
    scope: ModelPickerScope,
) -> ModelCatalogPicker {
    idle_catalog(
        info,
        catalog::available_models_for_auths(available_auths),
        scope,
    )
}

pub(super) fn model_picker_during_run(
    info: &RuntimeModelView,
    pending: Option<&rho_providers::model::catalog::ModelSelection>,
    available_auths: &[String],
    scope: ModelPickerScope,
) -> UiPicker {
    during_run_catalog(
        info,
        pending.map(|selection| (selection.provider.as_str(), selection.model.as_str())),
        catalog::available_models_for_auths(available_auths),
        scope,
    )
    .into_models()
}

/// The models a daemon session offers, as rows the pickers here lay out.
/// The daemon already chose them by auth, so they carry no auth modes.
pub(super) fn offered_models(
    options: &rho_protocol::ModelOptions,
) -> Vec<catalog::ModelCatalogEntry> {
    options
        .available
        .iter()
        .map(|choice| catalog::ModelCatalogEntry {
            provider: choice.model.provider.clone(),
            model: choice.model.model.clone(),
            display_name: choice.label.clone(),
            auth_modes: Vec::new(),
        })
        .collect()
}

/// [`effective_model_picker_scope`] for a daemon session, whose usable pins
/// are those among the models it `offered`.
pub(super) fn offered_model_picker_scope(
    scope: ModelPickerScope,
    favorite_models: &[String],
    offered: &[catalog::ModelCatalogEntry],
) -> ModelPickerScope {
    resolve_scope(
        scope,
        &favorites::normalized_favorite_models(favorite_models),
        offered,
    )
}

/// [`model_picker`] over the models a daemon session `offered`.
pub(super) fn offered_model_picker(
    info: &RuntimeModelView,
    offered: Vec<catalog::ModelCatalogEntry>,
    scope: ModelPickerScope,
) -> UiPicker {
    idle_catalog(info, offered, scope).into_models()
}

/// [`model_picker_during_run`] over the models a daemon session `offered`,
/// where `pending` is the model the daemon was asked for after the turn.
pub(super) fn offered_model_picker_during_run(
    info: &RuntimeModelView,
    pending: Option<&rho_protocol::ModelRef>,
    offered: Vec<catalog::ModelCatalogEntry>,
    scope: ModelPickerScope,
) -> UiPicker {
    during_run_catalog(
        info,
        pending.map(|model| (model.provider.as_str(), model.model.as_str())),
        offered,
        scope,
    )
    .into_models()
}

fn idle_catalog(
    info: &RuntimeModelView,
    available: Vec<catalog::ModelCatalogEntry>,
    scope: ModelPickerScope,
) -> ModelCatalogPicker {
    catalog_picker(
        "select model",
        CurrentModel {
            provider: &info.provider,
            model: &info.model,
            badge: "selected",
        },
        &info.favorite_models,
        available,
        scope,
        &info.keybindings,
    )
}

/// The picker a running turn opens: `pending` is the provider and model
/// already asked for once the turn ends.
fn during_run_catalog(
    info: &RuntimeModelView,
    pending: Option<(&str, &str)>,
    available: Vec<catalog::ModelCatalogEntry>,
    scope: ModelPickerScope,
) -> ModelCatalogPicker {
    let (provider, model, badge) = pending
        .map(|(provider, model)| (provider, model, "pending"))
        .unwrap_or((&info.provider, &info.model, "selected"));
    catalog_picker(
        "select model for next turn",
        CurrentModel {
            provider,
            model,
            badge,
        },
        &info.favorite_models,
        available,
        scope,
        &info.keybindings,
    )
}

/// Label of the conversation-model row.
pub(super) const USE_CONVERSATION_MODEL: &str = "Use conversation model";

/// Row value of every row that clears an agent's model override, whatever it
/// falls back to (see [`FallbackModelRow`] and "Same as classifier").
const CLEAR_MODEL_OVERRIDE: &str = "clear-override";

/// Separates the runtime key from the pass-through model in a Claude Code row
/// value.
///
/// Claude Code is not a Rho provider, so its rows cannot be addressed by a
/// `provider/model` reference. They carry [`CLAUDE_CLI_RUNTIME_KEY`] instead,
/// so config and picker keep one spelling of the runtime.
const CLAUDE_CODE_ROW_MODEL_SEPARATOR: char = ':';

/// What a selected internal-agent model row asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum InternalAgentModelRow {
    /// Clear the override: the agent falls back to the conversation model,
    /// its own file's model, or (for the permission screen) the classifier.
    ClearOverride,
    /// Delegate to the Claude Code CLI. `None` lets Claude Code choose.
    ClaudeCode { model: Option<String> },
    /// A Rho `provider/model` reference to resolve against the catalog.
    RhoModel(String),
    /// A decision model, asked over its host's decision API.
    Decision { provider: String, model: String },
}

/// Prefix of a decision-model row value, which is not a chat-model reference.
const DECISION_ROW_PREFIX: &str = "decision:";

/// The row value a decision-model row carries. Inverse of the decision arm of
/// [`parse_internal_agent_model_row`].
fn decision_row_value(provider: &str, model: &str) -> String {
    format!(
        "{DECISION_ROW_PREFIX}{}",
        rho_providers::provider::model_reference(provider, model)
    )
}

/// The row value a Claude Code row carries. Inverse of the Claude Code arm of
/// [`parse_internal_agent_model_row`].
fn claude_code_row_value(model: Option<&str>) -> String {
    format!(
        "{CLAUDE_CLI_RUNTIME_KEY}{CLAUDE_CODE_ROW_MODEL_SEPARATOR}{}",
        model.unwrap_or_default()
    )
}

pub(super) fn parse_internal_agent_model_row(value: &str) -> InternalAgentModelRow {
    if value == CLEAR_MODEL_OVERRIDE {
        return InternalAgentModelRow::ClearOverride;
    }
    if let Some((provider, model)) = value
        .strip_prefix(DECISION_ROW_PREFIX)
        .and_then(|reference| reference.split_once('/'))
    {
        return InternalAgentModelRow::Decision {
            provider: provider.into(),
            model: model.into(),
        };
    }
    match value
        .strip_prefix(CLAUDE_CLI_RUNTIME_KEY)
        .and_then(|rest| rest.strip_prefix(CLAUDE_CODE_ROW_MODEL_SEPARATOR))
    {
        Some(model) => InternalAgentModelRow::ClaudeCode {
            model: (!model.is_empty()).then(|| model.to_string()),
        },
        None => InternalAgentModelRow::RhoModel(value.to_string()),
    }
}

/// The row that clears an agent's model override, named for what the agent
/// falls back to. Every variant's row carries [`CLEAR_MODEL_OVERRIDE`] as
/// its value, which parses to [`InternalAgentModelRow::ClearOverride`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum FallbackModelRow {
    /// The agent follows the conversation model when it has no own model.
    Conversation { selected: bool },
    /// The agent runs the model its own (read-only) file names, shown as a
    /// `provider/model` reference or a bare model.
    AgentDefault { model: String, selected: bool },
    /// The agent has no conversation-model fallback, so the row would lie.
    Omitted,
}

/// Whether an internal-agent model picker offers Claude Code rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ClaudeCodeRows {
    /// This agent may delegate and `claude-agent-acp` is installed.
    Offered,
    /// This agent cannot delegate, or Claude Code is not installed.
    Omitted,
}

/// Which row an internal agent's picker marks as selected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum InternalAgentSelection {
    /// A Rho provider and model.
    RhoModel { provider: String, model: String },
    /// Claude Code, with the pass-through model it pins.
    ClaudeCode { model: Option<String> },
    /// Nothing configured yet.
    Unset,
}

impl InternalAgentSelection {
    /// The [`PickerItem::value`] of the row this selection marks, or `None`
    /// when nothing is configured.
    ///
    /// Encode half of the row vocabulary; [`parse_internal_agent_model_row`] is
    /// the decode half. The fallback row is not here because no selection
    /// names it: the caller offers it, so the caller asks for it by
    /// [`CLEAR_MODEL_OVERRIDE`].
    fn row_value(&self) -> Option<String> {
        match self {
            Self::RhoModel { provider, model } => {
                Some(rho_providers::provider::model_reference(provider, model))
            }
            Self::ClaudeCode { model } => Some(claude_code_row_value(model.as_deref())),
            Self::Unset => None,
        }
    }
}

pub(super) struct InternalAgentPickerInputs<'a> {
    pub(super) agent_id: &'a str,
    pub(super) current: InternalAgentSelection,
    pub(super) fallback: FallbackModelRow,
    pub(super) claude_code: ClaudeCodeRows,
    pub(super) favorite_models: &'a [String],
    pub(super) available_auths: &'a [String],
    pub(super) scope: ModelPickerScope,
    pub(super) keybindings: &'a Keybindings,
}

pub(super) fn internal_agent_model_picker(inputs: InternalAgentPickerInputs<'_>) -> UiPicker {
    let InternalAgentPickerInputs {
        agent_id,
        current,
        fallback,
        claude_code,
        favorite_models,
        available_auths,
        scope,
        keybindings,
    } = inputs;
    let rho_current = match &current {
        InternalAgentSelection::RhoModel { provider, model } => (provider.as_str(), model.as_str()),
        InternalAgentSelection::ClaudeCode { .. } | InternalAgentSelection::Unset => ("", ""),
    };
    let mut catalog = model_catalog(
        &format!("select model for {agent_id}"),
        CurrentModel {
            provider: rho_current.0,
            model: rho_current.1,
            badge: "selected",
        },
        favorite_models,
        available_auths,
        scope,
        keybindings,
    );

    let mut leading = Vec::new();
    let fallback_selected = match &fallback {
        FallbackModelRow::Conversation { selected } => {
            leading.push(conversation_model_row(*selected));
            *selected
        }
        FallbackModelRow::AgentDefault { model, selected } => {
            leading.push(agent_default_row(model, *selected));
            *selected
        }
        FallbackModelRow::Omitted => false,
    };
    if claude_code == ClaudeCodeRows::Offered {
        leading.extend(claude_code_rows(&current));
    }
    let leading_rows = leading.len();
    catalog.items.splice(0..0, leading);

    // A selected fallback row outranks `current`, which then still carries
    // the fallback model and so may also name a catalog row. A Rho model's
    // row is the catalog's, which knows the row an alias is listed under.
    let row_of = |value: String| catalog.items.iter().position(|item| item.value == value);
    catalog.current_row = match &current {
        _ if fallback_selected => row_of(CLEAR_MODEL_OVERRIDE.to_string()),
        InternalAgentSelection::RhoModel { .. } => {
            catalog.current_row.map(|row| row + leading_rows)
        }
        InternalAgentSelection::ClaudeCode { .. } | InternalAgentSelection::Unset => {
            current.row_value().and_then(row_of)
        }
    };
    catalog.into_internal_agent_models()
}

/// Which row the permission screen's picker marks as selected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ScreenSelection {
    /// No entry: the classifier's own model answers the screen.
    Classifier,
    Decision {
        provider: String,
        model: String,
    },
    Text {
        provider: String,
        model: String,
    },
}

pub(super) struct ScreenPickerInputs<'a> {
    pub(super) current: ScreenSelection,
    /// The classifier's `provider/model`, which answers the screen by default.
    pub(super) classifier: Option<String>,
    /// Discovered decision models, as `(provider, model)`.
    pub(super) decision_models: Vec<(String, String)>,
    pub(super) favorite_models: &'a [String],
    pub(super) available_auths: &'a [String],
    pub(super) scope: ModelPickerScope,
    pub(super) keybindings: &'a Keybindings,
}

/// The permission screen's model picker: the classifier's own model first,
/// then decision models, then the chat catalog as text models.
pub(super) fn screen_model_picker(inputs: ScreenPickerInputs<'_>) -> UiPicker {
    let ScreenPickerInputs {
        current,
        classifier,
        decision_models,
        favorite_models,
        available_auths,
        scope,
        keybindings,
    } = inputs;
    let (text_provider, text_model) = match &current {
        ScreenSelection::Text { provider, model } => (provider.as_str(), model.as_str()),
        ScreenSelection::Classifier | ScreenSelection::Decision { .. } => ("", ""),
    };
    let mut catalog = model_catalog(
        "Select permission screen model",
        CurrentModel {
            provider: text_provider,
            model: text_model,
            badge: "selected",
        },
        favorite_models,
        available_auths,
        scope,
        keybindings,
    );
    for item in &mut catalog.items {
        item.section = Some("Text models".into());
    }
    let selected_badge = |selected: bool| {
        selected.then(|| PickerBadge {
            text: "selected".into(),
            tone: PickerBadgeTone::Selected,
        })
    };
    let mut leading = vec![PickerItem {
        detail: Some(
            match &classifier {
                Some(classifier) => format!("The classifier model, {classifier}, answers the screen at low reasoning and shares its prompt cache with the review."),
                None => "The classifier model answers the screen at low reasoning and shares its prompt cache with the review.".into(),
            }
            .into(),
        ),
        badge: selected_badge(current == ScreenSelection::Classifier),
        allow_filter_completion: false,
        ..PickerItem::new("Same as classifier".into(), CLEAR_MODEL_OVERRIDE.into())
    }];
    leading.extend(decision_models.iter().map(|(provider, model)| {
        let selected = matches!(
            &current,
            ScreenSelection::Decision { provider: p, model: m } if p == provider && m == model
        );
        PickerItem {
            section: Some("Decision models".into()),
            detail: Some(
                "Answers with a probability for each option, without writing a review.".into(),
            ),
            badge: selected_badge(selected),
            ..PickerItem::new(
                rho_providers::provider::model_reference(provider, model),
                decision_row_value(provider, model),
            )
        }
    }));
    let leading_rows = leading.len();
    catalog.items.splice(0..0, leading);
    let wanted = match &current {
        ScreenSelection::Classifier => CLEAR_MODEL_OVERRIDE.to_string(),
        ScreenSelection::Decision { provider, model } => decision_row_value(provider, model),
        ScreenSelection::Text { provider, model } => {
            rho_providers::provider::model_reference(provider, model)
        }
    };
    let listed = match &current {
        // The catalog knows the row an alias is listed under.
        ScreenSelection::Text { .. } => catalog.current_row.map(|row| row + leading_rows),
        ScreenSelection::Classifier | ScreenSelection::Decision { .. } => {
            catalog.items.iter().position(|item| item.value == wanted)
        }
    };
    // A configured model that is not listed (an empty or logged-out decision
    // host, a model gone from the catalog) keeps its own row, so Enter on the
    // row the picker opens on never clears the entry.
    let selected = match listed {
        Some(index) => index,
        None => {
            let (section, label) = match &current {
                ScreenSelection::Decision { provider, model } => (
                    "Decision models",
                    rho_providers::provider::model_reference(provider, model),
                ),
                ScreenSelection::Text { .. } | ScreenSelection::Classifier => {
                    ("Text models", wanted.clone())
                }
            };
            // Last in its section: after the decision rows, or first of the
            // text rows.
            let index = 1 + decision_models.len();
            catalog.items.insert(
                index,
                PickerItem {
                    section: Some(section.into()),
                    detail: Some("Configured, but not listed by its provider now.".into()),
                    badge: selected_badge(true),
                    ..PickerItem::new(label, wanted)
                },
            );
            index
        }
    };
    catalog.current_row = Some(selected);
    catalog.into_internal_agent_models()
}

fn conversation_model_row(selected: bool) -> PickerItem {
    PickerItem {
        detail: Some("Follow the active conversation provider, model, and auth.".into()),
        badge: selected.then_some(PickerBadge {
            text: "selected".into(),
            tone: PickerBadgeTone::Selected,
        }),
        allow_filter_completion: false,
        ..PickerItem::new(USE_CONVERSATION_MODEL.into(), CLEAR_MODEL_OVERRIDE.into())
    }
}

fn agent_default_row(model: &str, selected: bool) -> PickerItem {
    PickerItem {
        detail: Some(format!("Run {model}, the model the agent's file names.").into()),
        badge: selected.then_some(PickerBadge {
            text: "selected".into(),
            tone: PickerBadgeTone::Selected,
        }),
        allow_filter_completion: false,
        ..PickerItem::new("Use agent default".into(), CLEAR_MODEL_OVERRIDE.into())
    }
}

/// Claude Code rows: the default, then each offered alias.
///
/// Choosing one also chooses the runtime, so the user never has to know that
/// Claude Code is a separate harness. Cost lands on the Claude subscription
/// rather than a Rho provider, which the detail text says outright.
fn claude_code_rows(current: &InternalAgentSelection) -> Vec<PickerItem> {
    let selected_model = match current {
        InternalAgentSelection::ClaudeCode { model } => Some(model.as_deref()),
        InternalAgentSelection::RhoModel { .. } | InternalAgentSelection::Unset => None,
    };
    let row = |model: Option<&str>, detail: String| PickerItem {
        detail: Some(detail.into()),
        badge: (selected_model == Some(model)).then_some(PickerBadge {
            text: "selected".into(),
            tone: PickerBadgeTone::Selected,
        }),
        ..PickerItem::new(
            rho_providers::provider::model_reference(
                claude_models::CLAUDE_CODE_SOURCE_LABEL,
                model.unwrap_or(claude_models::CLAUDE_DEFAULT_MODEL_BADGE),
            ),
            claude_code_row_value(model),
        )
    };
    let mut rows = vec![row(
        None,
        format!(
            "{CLAUDE_CODE_ROW_DETAIL} {}",
            claude_models::CLAUDE_DEFAULT_MODEL_DETAIL
        ),
    )];
    rows.extend(claude_models::CLAUDE_MODEL_ALIASES.iter().map(|alias| {
        row(
            Some(alias.name),
            format!("{CLAUDE_CODE_ROW_DETAIL} {}", alias.detail),
        )
    }));
    if let Some(Some(model)) = selected_model {
        if !claude_models::CLAUDE_MODEL_ALIASES
            .iter()
            .any(|alias| alias.name == model)
        {
            rows.push(row(Some(model), CLAUDE_CODE_ROW_DETAIL.into()));
        }
    }
    rows
}

const CLAUDE_CODE_ROW_DETAIL: &str =
    "Runs on Claude Code through claude-agent-acp and bills to your Claude subscription. Sign in with /login claude-code.";

struct CurrentModel<'a> {
    provider: &'a str,
    model: &'a str,
    badge: &'a str,
}

pub(super) struct ModelCatalogPicker {
    pub title: String,
    pub items: Vec<PickerItem>,
    /// The row of the current model, if listed; the picker opens on it,
    /// else on the first row.
    pub current_row: Option<usize>,
    pub key_hints: PickerKeyHints,
}

impl ModelCatalogPicker {
    fn into_picker(self, ctor: impl FnOnce(String, Vec<PickerItem>) -> UiPicker) -> UiPicker {
        let mut picker = ctor(self.title, self.items).with_key_hints(self.key_hints);
        picker.selected = self.current_row.unwrap_or(0);
        picker
    }

    pub(super) fn into_models(self) -> UiPicker {
        self.into_picker(UiPicker::models)
    }

    fn into_internal_agent_models(self) -> UiPicker {
        self.into_picker(UiPicker::internal_agent_models)
    }

    pub(super) fn into_edit_agent(self) -> UiPicker {
        self.into_picker(UiPicker::edit_agent)
    }
}

fn model_catalog(
    title: &str,
    current: CurrentModel<'_>,
    favorite_models: &[String],
    available_auths: &[String],
    scope: ModelPickerScope,
    keybindings: &Keybindings,
) -> ModelCatalogPicker {
    catalog_picker(
        title,
        current,
        favorite_models,
        catalog::available_models_for_auths(available_auths),
        scope,
        keybindings,
    )
}

/// Lays `available` out as a model picker: pins first, badged, in `scope`.
fn catalog_picker(
    title: &str,
    current: CurrentModel<'_>,
    favorite_models: &[String],
    mut available: Vec<catalog::ModelCatalogEntry>,
    scope: ModelPickerScope,
    keybindings: &Keybindings,
) -> ModelCatalogPicker {
    let CurrentModel {
        provider: current_provider,
        model: current_model,
        badge: selected_badge,
    } = current;
    // A current alias (`mistral-small-latest`) takes the row it is listed
    // under, or its own row where a daemon lists it in that row's place.
    let identity = rho_sessions::app::ModelIds::new(current_provider, current_model);
    let is_current =
        |entry: &catalog::ModelCatalogEntry| identity.is(&entry.provider, &entry.model);
    let favorites = favorites::normalized_favorite_models(favorite_models);
    let effective_scope = resolve_scope(scope, &favorites, &available);
    if effective_scope == ModelPickerScope::Pinned {
        available.retain(|entry| favorites::is_favorite(&favorites, &entry.provider, &entry.model));
    }
    let pin_key = keybindings.cycle_pinned_model.chrome_label();
    let scope_key = keybindings.toggle_tool_output.chrome_label();
    let ordered = favorites::reorder_models_by_favorites(available, &favorites);
    let current_row = ordered.iter().position(is_current);
    let items = ordered
        .into_iter()
        .map(|entry| {
            let pinned = favorites::is_favorite(&favorites, &entry.provider, &entry.model);
            let selected = is_current(&entry);
            // The current row picks the id as configured, so Enter on it
            // keeps a floating alias rather than pinning its listed id.
            let value = if selected {
                rho_providers::provider::model_reference(current_provider, current_model)
            } else {
                rho_providers::provider::model_reference(&entry.provider, &entry.model)
            };
            // A model of a preview runtime says so (Devin's).
            let preview =
                rho_other_agents::agent_runtime::AgentRuntime::of_model_provider(&entry.provider)
                    .is_preview();
            let parts = [
                pinned.then_some("pinned"),
                selected.then_some(selected_badge),
                preview.then_some("preview"),
            ];
            let tone = match (selected, pinned, preview) {
                (true, _, _) => Some(PickerBadgeTone::Selected),
                (false, true, _) => Some(PickerBadgeTone::Favorite),
                (false, false, true) => Some(PickerBadgeTone::Warning),
                (false, false, false) => None,
            };
            let badge = tone.map(|tone| PickerBadge {
                text: parts.into_iter().flatten().collect::<Vec<_>>().join(", "),
                tone,
            });
            PickerItem {
                detail: Some(
                    if pinned {
                        format!("Press {pin_key} to unpin this model.")
                    } else {
                        format!("Press {pin_key} to pin this model to the top of model pickers.")
                    }
                    .into(),
                ),
                badge,
                ..PickerItem::new(value.clone(), value)
            }
        })
        .collect::<Vec<_>>();

    ModelCatalogPicker {
        title: format!("{title} · {}", effective_scope.title_suffix()),
        items,
        current_row,
        key_hints: PickerKeyHints {
            pin_toggle: Some(pin_key),
            scope_toggle: Some(scope_key),
            tab: super::TabKey::CompleteFilter,
            ..Default::default()
        },
    }
}

#[cfg(test)]
#[path = "model_picker_tests.rs"]
mod tests;
