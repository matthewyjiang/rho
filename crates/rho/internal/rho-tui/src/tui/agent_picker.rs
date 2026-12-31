use rho_other_agents::prompt_policy::PromptPolicy;
use rho_sessions::config::agent_keys::internal_agent_requires_model;
use rho_sessions::{
    agent::{
        configured_model::{self, check_override_change, OverrideChange, OverrideState},
        AgentAccess, AgentCatalog, AgentCatalogEntry, AgentCatalogError, AgentOrigin,
        AgentRuntimeSpec, ModelPolicy, ModelSelection,
    },
    config::{InternalAgentModelConfig, InternalAgentTarget},
};

use super::{
    model_picker::{ClaudeCodeRows, FallbackModelRow, InternalAgentSelection},
    picker::{DetailBlock, DetailField, DetailSheet, DetailTone, ExcerptAnchor, OverlayChrome},
    ComposerMode, PickerBadge, PickerBadgeTone, PickerItem, PickerLayout, RuntimeModelView,
    UiPicker,
};

/// Where an internal-agent model picker was opened from, which decides what a
/// selection means and where the user lands afterwards.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum InternalAgentModelPickerOrigin {
    /// Opened from the agents picker; reopen it after a selection.
    AgentsPicker,
    /// Opened at interactive startup when permission mode is already Auto with
    /// no classifier model. Selection keeps Auto; cancel falls back to
    /// Supervised. Opens alone in the composer (no parent picker).
    PermissionModeStartup,
    /// Opened by `/permissions auto` with no classifier model. Selection turns
    /// Auto on and offers the screen model; cancel keeps the mode as it was.
    PermissionModeCommand,
    /// The permission screen's picker, offered once `/permissions auto` has a
    /// classifier model. Cancel leaves the screen as configured.
    PermissionScreenSetup,
}

impl InternalAgentModelPickerOrigin {
    /// True when the picker replaces the composer alone (no parent to return to).
    pub(super) fn opens_standalone(self) -> bool {
        match self {
            Self::AgentsPicker => false,
            Self::PermissionModeStartup
            | Self::PermissionModeCommand
            | Self::PermissionScreenSetup => true,
        }
    }
}

/// What an agent runs once its `[internal_agents.<id>]` entry is cleared.
#[derive(Clone, Debug)]
pub(super) enum AgentModelDefault {
    /// An internal agent: the conversation model, unless it needs its own.
    Internal,
    /// A read-only catalog agent (a plugin agent): the model its file names.
    Definition(ModelPolicy),
}

/// The agent an open model or reasoning picker configures.
#[derive(Clone, Debug)]
pub(super) struct AgentModelTarget {
    pub(super) id: String,
    pub(super) origin: InternalAgentModelPickerOrigin,
    pub(super) default: AgentModelDefault,
}

/// Picker inputs for one agent's current model.
struct AgentPickerModel {
    current: InternalAgentSelection,
    fallback: FallbackModelRow,
}

pub(super) struct AgentModelView<'a> {
    provider: &'a str,
    model: &'a str,
    internal_agents: &'a std::collections::BTreeMap<String, InternalAgentModelConfig>,
}

impl<'a> From<&'a RuntimeModelView> for AgentModelView<'a> {
    fn from(runtime: &'a RuntimeModelView) -> Self {
        Self {
            provider: &runtime.provider,
            model: &runtime.model,
            internal_agents: &runtime.internal_agents,
        }
    }
}

#[cfg(test)]
impl<'a> From<&'a rho_sessions::config::Config> for AgentModelView<'a> {
    fn from(config: &'a rho_sessions::config::Config) -> Self {
        Self {
            provider: config
                .conversation_model
                .as_ref()
                .map_or("", |chosen| &chosen.provider),
            model: config
                .conversation_model
                .as_ref()
                .map_or("", |chosen| &chosen.model),
            internal_agents: &config.internal_agents,
        }
    }
}

/// Wrapped rows of prompt text the collapsed detail shows before Enter opens
/// the full prompt. Sized so the fact sheet plus excerpt fits a 24-row
/// terminal's detail pane.
const PROMPT_EXCERPT_ROWS: usize = 3;

pub(super) fn agent_picker(catalog: AgentCatalog, models: AgentModelView<'_>) -> UiPicker {
    let mut entries = catalog.iter_with_internal().collect::<Vec<_>>();
    // Stable, so catalog order holds within a section.
    entries.sort_by_key(|entry| agent_section(entry.metadata.origin).0);
    // First, so a broken file and its reason are in view as the picker opens.
    let items = catalog
        .skipped()
        .iter()
        .map(skipped_file_item)
        .chain(entries.into_iter().map(|entry| agent_item(entry, &models)))
        .collect();
    UiPicker::view_agent("Loaded agents", items)
        .with_restore_status("loaded agents")
        .with_key_hints(super::PickerKeyHints {
            row_delete: true,
            ..Default::default()
        })
        .with_layout(PickerLayout::Overlay)
        .with_overlay_chrome(OverlayChrome {
            nav_label: " AGENTS".into(),
            detail_label: Some(" DETAILS".into()),
            nav_keys_hint: "↑↓ agents".into(),
        })
}

/// How `/agents` shows each [`AgentAccess`]: the nav marker, the Enter
/// verb, and the detail tag.
fn selection_verb(access: AgentAccess) -> &'static str {
    match access {
        AgentAccess::Editable => "edit",
        AgentAccess::Internal | AgentAccess::ModelOnly => "configure",
        AgentAccess::ReadOnly => "view prompt",
    }
}

fn tone(access: AgentAccess) -> PickerBadgeTone {
    match access {
        AgentAccess::Editable => PickerBadgeTone::Editable,
        AgentAccess::Internal | AgentAccess::ModelOnly => PickerBadgeTone::Warning,
        AgentAccess::ReadOnly => PickerBadgeTone::Muted,
    }
}

/// One-glyph nav marker; editable agents get the accent.
fn marker(access: AgentAccess) -> PickerBadge {
    PickerBadge {
        text: "●".into(),
        tone: tone(access),
    }
}

/// Right-aligned tag on the detail title.
fn tag(access: AgentAccess) -> PickerBadge {
    let text = match access {
        AgentAccess::Editable => "● editable",
        AgentAccess::Internal => "● internal",
        AgentAccess::ModelOnly => "● model only",
        AgentAccess::ReadOnly => "● read-only",
    };
    PickerBadge {
        text: text.into(),
        tone: tone(access),
    }
}

/// Nav section and its display rank. Sorting by rank groups the catalog so
/// headers answer "which of these can I change?" at a glance.
fn agent_section(origin: AgentOrigin) -> (u8, &'static str) {
    match origin {
        AgentOrigin::RhoHome | AgentOrigin::Project => (0, "YOURS"),
        AgentOrigin::Workflow => (1, "WORKFLOW"),
        AgentOrigin::AgentsHome => (2, "SHARED"),
        AgentOrigin::UserPlugin | AgentOrigin::ProjectPlugin => (3, "PLUGIN"),
        AgentOrigin::BuiltIn => (4, "BUILT IN"),
        AgentOrigin::Internal => (5, "INTERNAL"),
    }
}

fn agent_item(entry: &AgentCatalogEntry, models: &AgentModelView<'_>) -> PickerItem {
    let definition = &entry.definition;
    let access = AgentAccess::of(entry);
    PickerItem {
        section: Some(agent_section(entry.metadata.origin).1.into()),
        detail: Some(agent_detail(entry, access, models).into()),
        badge: Some(marker(access)),
        selection_verb: Some(selection_verb(access)),
        ..PickerItem::new(definition.id.to_string(), definition.id.to_string())
    }
}

/// Starts the value of a skipped file's row. No agent id contains a colon.
const SKIPPED_FILE_VALUE: &str = "skipped:";

/// Whether a row's `value` stands for a skipped file rather than an agent.
pub(super) fn is_skipped_file(value: &str) -> bool {
    value.starts_with(SKIPPED_FILE_VALUE)
}

/// A definition file discovery skipped, with the reason as its detail.
fn skipped_file_item(error: &AgentCatalogError) -> PickerItem {
    let path = rho_other_agents::paths::display(&error.path);
    let name = error
        .path
        .file_name()
        .map_or_else(|| path.clone(), |name| name.to_string_lossy().into_owned());
    let reason = match &error.field {
        Some(field) => format!("{field}: {}", error.message),
        None => error.message.clone(),
    };
    let badge = |text: &str| PickerBadge {
        text: text.into(),
        tone: PickerBadgeTone::Error,
    };
    let detail = DetailSheet {
        blocks: vec![
            DetailBlock::Title {
                text: name.clone(),
                tag: Some(badge("● skipped")),
            },
            DetailBlock::Rule,
            DetailBlock::Fields(vec![DetailField::new(
                "Source",
                path.clone(),
                DetailTone::Normal,
            )
            .keep_end()]),
            DetailBlock::Rule,
            DetailBlock::Error(reason),
        ],
    };
    PickerItem {
        section: Some("SKIPPED".into()),
        detail: Some(detail.into()),
        badge: Some(badge("●")),
        selection_verb: Some("close"),
        ..PickerItem::new(name, format!("{SKIPPED_FILE_VALUE}{path}"))
    }
}

fn agent_detail(
    entry: &AgentCatalogEntry,
    access: AgentAccess,
    models: &AgentModelView<'_>,
) -> DetailSheet {
    let definition = &entry.definition;
    let ModelFields {
        model,
        reasoning,
        fast,
    } = agent_model_fields(entry, models);
    let mut fields = vec![
        DetailField::new(
            "Runtime",
            definition.runtime.runtime().to_string(),
            DetailTone::Normal,
        ),
        model,
        reasoning,
        agent_tools_field(definition),
    ];
    if fast {
        fields.push(DetailField::new("Fast", "on", DetailTone::Normal));
    }
    if let AgentRuntimeSpec::ClaudeCli(config) = &definition.runtime {
        fields.push(if config.inherit_claude_config {
            DetailField::new("Claude config", "inherit", DetailTone::Normal)
        } else {
            DetailField::new("Claude config", "closed", DetailTone::Muted)
        });
    }
    fields.push(agent_source_field(entry));

    let mut blocks = vec![DetailBlock::Title {
        text: definition.id.to_string(),
        tag: Some(tag(access)),
    }];
    if !definition.description.is_empty() {
        blocks.push(DetailBlock::Paragraph(definition.description.to_string()));
    }
    blocks.push(DetailBlock::Rule);
    blocks.push(DetailBlock::Fields(fields));
    blocks.push(DetailBlock::Rule);
    blocks.extend(agent_prompt_blocks(definition, access));
    DetailSheet { blocks }
}

/// Model, reasoning, and whether the agent runs fast, as bind resolves them.
struct ModelFields {
    model: DetailField,
    reasoning: DetailField,
    fast: bool,
}

fn agent_model_fields(entry: &AgentCatalogEntry, models: &AgentModelView<'_>) -> ModelFields {
    let definition = &entry.definition;
    let state = configured_model::model_state(entry, models.internal_agents);
    let model = match &state.entry {
        OverrideState::Internal(configured) => {
            internal_agent_model_field(definition.id.as_str(), *configured, models)
        }
        // Bind refuses this agent until the entry goes, so say so here.
        OverrideState::Refused {
            entry: configured, ..
        } => DetailField::new("Model", configured.display_reference(), DetailTone::Warning)
            .with_note(format!("[internal_agents.{}] cannot apply", definition.id)),
        OverrideState::Declared => model_policy_field(&definition.model_policy()),
        // Only plugin agents get the set/clear picker; for a file the user
        // can edit, name the entry that wins over its model.
        OverrideState::Applies { policy, .. } if entry.metadata.origin.is_plugin() => {
            model_policy_field(policy).with_note("override")
        }
        OverrideState::Applies { policy, .. } => model_policy_field(policy)
            .with_note(format!("override from [internal_agents.{}]", definition.id)),
    };
    ModelFields {
        model,
        reasoning: reasoning_field(state.reasoning),
        fast: state.fast,
    }
}

fn internal_agent_model_field(
    id: &str,
    configured: Option<&InternalAgentModelConfig>,
    models: &AgentModelView<'_>,
) -> DetailField {
    match configured {
        Some(selection) => {
            DetailField::new("Model", selection.display_reference(), DetailTone::Normal)
                .with_note("override")
        }
        None if internal_agent_requires_model(id) => {
            DetailField::new("Model", "not selected", DetailTone::Warning)
                .with_note("no conversation fallback")
        }
        None => DetailField::new(
            "Model",
            rho_providers::provider::model_reference(models.provider, models.model),
            DetailTone::Muted,
        )
        .with_note("conversation model"),
    }
}

fn model_policy_field(policy: &ModelPolicy) -> DetailField {
    match policy {
        ModelPolicy::Inherit => DetailField::new("Model", "inherit", DetailTone::Muted),
        ModelPolicy::Prefer(selection) => {
            DetailField::new("Model", model_name(selection), DetailTone::Normal).with_note("prefer")
        }
        ModelPolicy::Require(selection) => {
            DetailField::new("Model", model_name(selection), DetailTone::Normal)
                .with_note("require")
        }
        ModelPolicy::Select(selection) => {
            DetailField::new("Model", model_name(selection), DetailTone::Normal)
        }
    }
}

fn reasoning_field(level: Option<rho_sessions::agent::ReasoningLevel>) -> DetailField {
    match level {
        Some(level) => DetailField::new("Reasoning", level.to_string(), DetailTone::Normal),
        None => DetailField::new("Reasoning", "inherit", DetailTone::Muted),
    }
}

fn agent_tools_field(definition: &rho_sessions::agent::AgentDefinition) -> DetailField {
    let summary = definition.tools_summary();
    let tone = if summary == "none" {
        DetailTone::Muted
    } else {
        DetailTone::Normal
    };
    DetailField::new("Tools", summary, tone)
}

/// The file path when there is one (the nav section already names the
/// source kind), kept to one row with its tail visible.
fn agent_source_field(entry: &AgentCatalogEntry) -> DetailField {
    match entry.metadata.path.as_deref() {
        Some(path) => DetailField::new(
            "Source",
            rho_other_agents::paths::display(path),
            DetailTone::Normal,
        )
        .keep_end(),
        None => DetailField::new("Source", "embedded in rho", DetailTone::Muted),
    }
}

/// Prompt heading with the policy and size, then the body. Editable and
/// read-only agents show a short excerpt because Enter opens the full text
/// (editor or read-only view). Enter on an internal or model-only agent
/// configures its model instead, so the scrollable detail pane is the only
/// place its full prompt can appear, and it shows all of it.
fn agent_prompt_blocks(
    definition: &rho_sessions::agent::AgentDefinition,
    access: AgentAccess,
) -> Vec<DetailBlock> {
    let (policy, text) = prompt_policy_parts(&definition.prompt);
    let status = match text.lines().count() {
        0 => policy.to_string(),
        1 => format!("{policy} · 1 line"),
        lines => format!("{policy} · {lines} lines"),
    };
    let mut blocks = vec![DetailBlock::Heading {
        label: "PROMPT".into(),
        status,
    }];
    if text.trim().is_empty() {
        blocks.push(DetailBlock::Muted("(no prompt body)".into()));
        return blocks;
    }
    blocks.push(match access {
        AgentAccess::Internal | AgentAccess::ModelOnly => DetailBlock::Muted(text.to_string()),
        AgentAccess::Editable | AgentAccess::ReadOnly => DetailBlock::Excerpt {
            text: text.to_string(),
            rows: PROMPT_EXCERPT_ROWS,
            anchor: ExcerptAnchor::Start,
        },
    });
    blocks
}

/// Human policy label and body of an agent prompt.
pub(super) fn prompt_policy_parts(prompt: &PromptPolicy) -> (&'static str, &str) {
    match prompt {
        PromptPolicy::Extend(text) => ("extends system prompt", text),
        PromptPolicy::Replace(text) => ("replaces system prompt", text),
    }
}

/// Whether the picker of agent `id`, whose access is `access`, offers
/// Claude Code.
///
/// Both halves must hold: the agent has to accept a delegated run, and the
/// `claude-agent-acp` adapter has to be installed. Offering rows Rho cannot run would
/// move the failure to the first advisor call.
fn claude_code_rows_for(access: AgentAccess, id: &str) -> ClaudeCodeRows {
    if check_override_change(access, id, OverrideChange::ClaudeCli).is_ok()
        && rho_other_agents::claude_runtime::executable::resolve(
            &rho_other_agents::ambient::Ambient::ThisProcess,
        )
        .is_ok()
    {
        ClaudeCodeRows::Offered
    } else {
        ClaudeCodeRows::Omitted
    }
}

fn model_name(selection: &ModelSelection) -> String {
    selection
        .provider
        .as_ref()
        .map(|provider| rho_providers::provider::model_reference(provider, &selection.model))
        .unwrap_or_else(|| selection.model.clone())
}

/// The picker row a stored `[internal_agents.<id>]` entry marks.
fn configured_selection(selection: &InternalAgentModelConfig) -> InternalAgentSelection {
    match &selection.target {
        InternalAgentTarget::Rho(rho) => InternalAgentSelection::RhoModel {
            provider: rho.provider.clone(),
            model: rho.model.clone(),
        },
        InternalAgentTarget::ClaudeCli { model } => InternalAgentSelection::ClaudeCode {
            model: model.clone(),
        },
    }
}

impl super::App {
    /// Builds the model picker for an agent's `[internal_agents]` entry and
    /// records what a selection means. Callers place the picker themselves,
    /// because the agents and config pickers open it as a child while
    /// `/advisor` opens it alone.
    pub(super) fn internal_agent_model_picker(&mut self, target: AgentModelTarget) -> UiPicker {
        self.refresh_available_auths();
        let id = target.id.as_str();
        let (access, current) = match &target.default {
            AgentModelDefault::Internal => {
                (AgentAccess::Internal, self.internal_agent_picker_model(id))
            }
            AgentModelDefault::Definition(model) => (
                AgentAccess::ModelOnly,
                self.catalog_agent_picker_model(id, model),
            ),
        };
        let scope = self.resolved_model_picker_scope();
        let picker = super::model_picker::internal_agent_model_picker(
            super::model_picker::InternalAgentPickerInputs {
                agent_id: id,
                current: current.current,
                fallback: current.fallback,
                claude_code: claude_code_rows_for(access, id),
                favorite_models: &self.info.runtime.favorite_models,
                available_auths: &self.available_auths,
                scope,
                keybindings: &self.info.runtime.keybindings,
            },
        );
        self.internal_agent_model_target = Some(target);
        picker
    }

    /// Model shown as selected in an internal agent's picker, and whether the
    /// conversation-model row belongs there.
    fn internal_agent_picker_model(&self, id: &str) -> AgentPickerModel {
        let requires_model =
            check_override_change(AgentAccess::Internal, id, OverrideChange::Clear).is_err();
        match self.info.runtime.internal_agents.get(id) {
            Some(selection) => AgentPickerModel {
                current: configured_selection(selection),
                fallback: if requires_model {
                    FallbackModelRow::Omitted
                } else {
                    FallbackModelRow::Conversation { selected: false }
                },
            },
            None if requires_model => AgentPickerModel {
                current: InternalAgentSelection::Unset,
                fallback: FallbackModelRow::Omitted,
            },
            None => AgentPickerModel {
                current: InternalAgentSelection::RhoModel {
                    provider: self.info.runtime.provider.clone(),
                    model: self.info.runtime.model.clone(),
                },
                fallback: FallbackModelRow::Conversation { selected: true },
            },
        }
    }

    /// Model shown as selected in a read-only catalog agent's picker: the
    /// override, else the model its file names, which the fallback row
    /// restores.
    fn catalog_agent_picker_model(&self, id: &str, model: &ModelPolicy) -> AgentPickerModel {
        let configured = self.info.runtime.internal_agents.get(id);
        let selected = configured.is_none();
        let (fallback, default_current) = match model.selection() {
            None => (
                FallbackModelRow::Conversation { selected },
                InternalAgentSelection::RhoModel {
                    provider: self.info.runtime.provider.clone(),
                    model: self.info.runtime.model.clone(),
                },
            ),
            Some(selection) => (
                FallbackModelRow::AgentDefault {
                    model: model_name(selection),
                    selected,
                },
                match &selection.provider {
                    Some(provider) => InternalAgentSelection::RhoModel {
                        provider: provider.clone(),
                        model: selection.model.clone(),
                    },
                    None => InternalAgentSelection::Unset,
                },
            ),
        };
        AgentPickerModel {
            current: configured.map_or(default_current, configured_selection),
            fallback,
        }
    }

    /// Opens the model picker for an internal agent, placed by origin: as a
    /// child when a parent picker waits underneath, alone in the composer for
    /// `/advisor on`. Reports whether it opened; with no cached models it
    /// names the fix instead of showing an empty list.
    pub(super) fn open_internal_agent_model_picker(
        &mut self,
        id: &str,
        origin: InternalAgentModelPickerOrigin,
    ) -> bool {
        self.open_agent_model_picker(AgentModelTarget {
            id: id.to_string(),
            origin,
            default: AgentModelDefault::Internal,
        })
    }

    /// Opens the model picker for `target`, placed as
    /// [`Self::open_internal_agent_model_picker`] describes.
    fn open_agent_model_picker(&mut self, target: AgentModelTarget) -> bool {
        let origin = target.origin;
        let picker = self.internal_agent_model_picker(target);
        if picker.items.is_empty() {
            self.internal_agent_model_target = None;
            self.report_missing_cached_provider_models();
            return false;
        }
        if origin.opens_standalone() {
            self.input_ui.set_composer(ComposerMode::Picker(picker));
        } else {
            self.open_child_picker(picker)
        }
        true
    }

    pub(super) fn open_selected_internal_agent_model_picker(&mut self, id: &str) -> bool {
        let internal = rho_sessions::config::agent_keys::is_internal_agent_id(id);
        if internal {
            self.open_internal_agent_model_picker(id, InternalAgentModelPickerOrigin::AgentsPicker);
        }
        internal
    }

    /// Enter on a model-only agent in `/agents`: pick the model that
    /// overrides its file's.
    pub(super) fn open_catalog_agent_model_picker(&mut self, entry: &AgentCatalogEntry) {
        self.open_agent_model_picker(AgentModelTarget {
            id: entry.definition.id.to_string(),
            origin: InternalAgentModelPickerOrigin::AgentsPicker,
            default: AgentModelDefault::Definition(entry.definition.model_policy().into_owned()),
        });
    }

    pub(super) fn execute_agents_command(&mut self) -> anyhow::Result<()> {
        if self.open_agents_picker() {
            self.set_status("loaded agents");
        }
        Ok(())
    }

    /// Opens the agents picker on a fresh catalog. On a load failure, reports
    /// it and leaves the composer on input; returns whether the picker opened.
    pub(super) fn open_agents_picker(&mut self) -> bool {
        let Some(catalog) = self.load_agents_or_report() else {
            self.input_ui.set_composer(ComposerMode::Input);
            return false;
        };
        let picker = self.agents_picker(catalog);
        self.input_ui.set_composer(ComposerMode::Picker(picker));
        true
    }

    /// Discovers agents for the session cwd, reporting a failure in the
    /// transcript. The picker lists skipped definition files. The composer is
    /// left for the caller to settle.
    pub(super) fn load_agents_or_report(&mut self) -> Option<AgentCatalog> {
        match AgentCatalog::discover(
            &self.info.runtime.cwd,
            rho_sessions::workspace::ProjectTrusts::of_this_process(),
        ) {
            Ok(catalog) => Some(catalog),
            Err(error) => {
                self.insert_entry(&super::Entry::Error(format!(
                    "could not load agents: {error}"
                )));
                self.set_status("agent load failed");
                None
            }
        }
    }

    fn agents_picker(&self, catalog: AgentCatalog) -> UiPicker {
        let mut picker = agent_picker(catalog, AgentModelView::from(&self.info.runtime));
        if let Some(target) = self.internal_agent_model_target.as_ref() {
            Self::restore_picker_position(&mut picker, &target.id, String::new());
        }
        picker
    }

    /// After `/agents` wrote or removed a definition: tell the session and
    /// rebuild the picker for the caller to position and open. `None`
    /// (composer on input) when the reload failed. A failed notice is
    /// reported but never undoes the disk change, which subsequent launches
    /// already use.
    pub(super) fn agents_picker_after_change(&mut self) -> Option<UiPicker> {
        let Some(catalog) = self.load_agents_or_report() else {
            self.input_ui.set_composer(ComposerMode::Input);
            return None;
        };
        // The daemon reads the definitions itself and tells the model; its
        // notice says when it had to.
        if let Err(error) = self.configure_daemon(rho_protocol::SessionChange::AgentCatalog) {
            self.insert_entry(&super::Entry::Error(format!(
                "could not tell the model about the agent change: {error}"
            )));
        }
        Some(self.agents_picker(catalog))
    }
}

#[cfg(test)]
#[path = "agent_picker_tests.rs"]
mod tests;
