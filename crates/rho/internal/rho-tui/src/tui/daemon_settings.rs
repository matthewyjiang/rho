//! The daemon's settings as the TUI shows them (#1720).
//!
//! Once it attaches, a followed session registers the `tui` client's
//! settings, then reads the agent schema and both namespaces' values
//! (`daemon_settings_read`), and again on the new connection after the
//! daemon restarts; `rho/config/changed` keeps them current. It reads the
//! models a model setting may take there too, which `rho/model/changed`
//! keeps current. [`DaemonSettings`] is that cache, and maps it to
//! `/config` rows; `settings_screen` owns the pages and what choosing a row
//! does.

use std::collections::BTreeMap;

use rho_protocol::{
    Applies, ClientName, ConfigChangedParams, ConfigError, ConfigGetResponse, ConfigNamespace,
    ConfigRevision, ConfigSchema, ConfigSchemaAnswer, ModelChoice, ModelList, ModelRuntime,
    ModelSelection, SettingChange, SettingEntry, SettingKey, SettingKind, SettingSpec,
    SettingValue, ValueSource,
};

use rho_daemon_link::machines_sync::View;

use super::{
    config_row::ConfigRow, picker::PickerDetail, sync_state::SyncReading, PickerBadge,
    PickerBadgeTone, PickerItem,
};

/// The `tui` client's namespace name.
const TUI_CLIENT: &str = "tui";

/// The agent setting a daemon from before [`SettingSpec::read_only`]
/// refuses without saying so: `/config` leaves it out by key too.
// NEXT_MAJOR(rho-protocol): drop this key fallback and filter by `read_only` alone once every supported daemon sends the flag.
const PRE_READ_ONLY_REFUSED: &str = "behavior.credential_store";

/// The settings namespaces the TUI reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum SettingsNamespace {
    /// `config.toml`, described by the daemon's schema.
    Agent,
    /// `clients/tui.toml`, described by the TUI's own registry.
    Tui,
}

impl SettingsNamespace {
    pub(super) fn wire(self) -> ConfigNamespace {
        match self {
            Self::Agent => ConfigNamespace::Agent,
            Self::Tui => ConfigNamespace::Client { name: tui_client() },
        }
    }

    fn of(namespace: &ConfigNamespace) -> Option<Self> {
        match namespace {
            ConfigNamespace::Agent => Some(Self::Agent),
            ConfigNamespace::Client { name } if name.as_str() == TUI_CLIENT => Some(Self::Tui),
            _ => None,
        }
    }
}

pub(crate) fn tui_client() -> ClientName {
    ClientName::new(TUI_CLIENT).expect("`tui` is a valid client name")
}

/// What is said of a settings file that doesn't load, without why.
pub(super) const LAST_GOOD: &str = "could not use the edited settings, so the last good ones stay";

/// [`LAST_GOOD`], and the `problems` that keep the file from loading, each
/// with the setting it is about, which its message leaves out.
pub(super) fn unused_edits(problems: &[ConfigError]) -> String {
    let messages: Vec<_> = (problems.iter())
        .map(|problem| match &problem.key {
            Some(key) => format!("`{key}`: {}", problem.message),
            None => problem.message.clone(),
        })
        .collect();
    format!("{LAST_GOOD}: {}", messages.join("; "))
}

/// One namespace's values, as the daemon last sent them.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct NamespaceValues {
    pub(super) revision: ConfigRevision,
    pub(super) values: BTreeMap<SettingKey, SettingEntry>,
    /// Problems in the file; the daemon keeps its last good values.
    pub(super) errors: Vec<ConfigError>,
}

impl From<ConfigGetResponse> for NamespaceValues {
    fn from(response: ConfigGetResponse) -> Self {
        Self {
            revision: response.revision,
            values: response.values,
            errors: response.errors,
        }
    }
}

/// What one `rho/config/changed` did to the cache.
#[derive(Debug, PartialEq)]
pub(super) struct Applied {
    pub(super) namespace: SettingsNamespace,
    /// Only the entries that changed, so a live setting the TUI changed
    /// for itself, such as Alt+S streaming, survives another's change.
    pub(super) changed: BTreeMap<SettingKey, SettingEntry>,
    /// The namespace's problems, when they changed; empty otherwise, or
    /// once the file is fixed.
    pub(super) new_problems: Vec<ConfigError>,
}

/// What the TUI knows of the daemon's settings.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct DaemonSettings {
    schema: ConfigSchema,
    /// The agent settings that also take [`SettingValue::UNLIMITED`].
    unlimited: Vec<SettingKey>,
    /// The agent settings rho chooses a value for while they are unset.
    automatic: Vec<SettingKey>,
    tui_specs: Vec<SettingSpec>,
    agent: NamespaceValues,
    tui: NamespaceValues,
    /// The models a model setting may take, as `rho/model/list` answered
    /// this process.
    models: ListedModels,
    sync: SyncReading,
}

/// The models a model setting may take, as the daemon listed them.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum ListedModels {
    Listed(ModelList),
    /// The daemon could not list them, and said why: a build older than
    /// `rho/model/list`, or a config file that does not load. The other
    /// settings still show; a model setting offers no models until the
    /// settings are read again.
    Unlisted(String),
}

impl DaemonSettings {
    pub(crate) fn new(
        answer: ConfigSchemaAnswer,
        tui_specs: Vec<SettingSpec>,
        agent: NamespaceValues,
        tui: NamespaceValues,
        models: ListedModels,
    ) -> Self {
        let ConfigSchemaAnswer {
            mut schema,
            unlimited,
            automatic,
            ..
        } = answer;
        // `/config` leaves out what `rho/config/set` refuses, such as the
        // credential store, which `rho credential-store set` and the login
        // question change through `rho/auth/choose_store`; but for the trust
        // in projects' hooks, which `hooks_trust` changes.
        schema.settings.retain(|spec| match spec.key.as_str() {
            super::hooks_trust::KEY => true,
            key => !spec.read_only && key != PRE_READ_ONLY_REFUSED,
        });
        Self {
            schema,
            unlimited,
            automatic,
            tui_specs,
            agent,
            tui,
            models,
            sync: SyncReading::Unsupported,
        }
    }

    /// What this machine syncs, whether it does or not; `None` when that
    /// could not be read.
    pub(super) fn sync(&self) -> Option<&View> {
        match &self.sync {
            SyncReading::Read(view) => Some(view),
            SyncReading::Unsupported | SyncReading::Failed(_) => None,
        }
    }

    pub(super) fn sync_reading(&self) -> &SyncReading {
        &self.sync
    }

    pub(super) fn set_sync(&mut self, reading: SyncReading) {
        self.sync = reading;
    }

    /// The models rho runs that a model setting may take.
    pub(super) fn models(&self) -> &[ModelChoice] {
        self.listed().map_or(&[], |list| &list.models)
    }

    /// Why the daemon could not list the models, when it could not.
    pub(super) fn unlisted_models(&self) -> Option<&str> {
        match &self.models {
            ListedModels::Listed(_) => None,
            ListedModels::Unlisted(error) => Some(error),
        }
    }

    fn listed(&self) -> Option<&ModelList> {
        match &self.models {
            ListedModels::Listed(list) => Some(list),
            ListedModels::Unlisted(_) => None,
        }
    }

    /// Takes in a `rho/model/changed`.
    pub(super) fn set_models(&mut self, models: ModelList) {
        self.models = ListedModels::Listed(models);
    }

    /// Takes in a `rho/config/changed`; `None` for a namespace the TUI
    /// never read.
    pub(super) fn apply(&mut self, changed: ConfigChangedParams) -> Option<Applied> {
        let namespace = SettingsNamespace::of(&changed.namespace)?;
        let current = self.values_mut(namespace);
        current.revision = changed.revision;
        current.values.extend(changed.values.clone());
        let new_problems = if current.errors == changed.errors {
            Vec::new()
        } else {
            changed.errors.clone()
        };
        current.errors = changed.errors;
        Some(Applied {
            namespace,
            changed: changed.values,
            new_problems,
        })
    }

    /// Every problem in the files, as when the settings were first read.
    pub(super) fn problems(&self) -> Vec<ConfigError> {
        [&self.agent, &self.tui]
            .into_iter()
            .flat_map(|values| values.errors.iter().cloned())
            .collect()
    }

    pub(super) fn values(&self, namespace: SettingsNamespace) -> &NamespaceValues {
        match namespace {
            SettingsNamespace::Agent => &self.agent,
            SettingsNamespace::Tui => &self.tui,
        }
    }

    fn values_mut(&mut self, namespace: SettingsNamespace) -> &mut NamespaceValues {
        match namespace {
            SettingsNamespace::Agent => &mut self.agent,
            SettingsNamespace::Tui => &mut self.tui,
        }
    }

    fn specs(&self, namespace: SettingsNamespace) -> &[SettingSpec] {
        match namespace {
            SettingsNamespace::Agent => &self.schema.settings,
            SettingsNamespace::Tui => &self.tui_specs,
        }
    }

    pub(super) fn spec(
        &self,
        namespace: SettingsNamespace,
        key: &SettingKey,
    ) -> Option<&SettingSpec> {
        self.specs(namespace).iter().find(|spec| &spec.key == key)
    }

    /// Whether `key` is a number that also takes [`SettingValue::UNLIMITED`].
    pub(super) fn takes_unlimited(&self, namespace: SettingsNamespace, key: &SettingKey) -> bool {
        match namespace {
            SettingsNamespace::Agent => self.unlimited.contains(key),
            SettingsNamespace::Tui => false,
        }
    }

    /// Whether rho chooses `key`'s value while it is unset.
    pub(super) fn is_automatic(&self, namespace: SettingsNamespace, key: &SettingKey) -> bool {
        match namespace {
            SettingsNamespace::Agent => self.automatic.contains(key),
            SettingsNamespace::Tui => false,
        }
    }

    /// The value the automatic setting `key` has on this machine once it is
    /// reset; `None` when that is not one value.
    pub(super) fn automatic_value(&self, key: &SettingKey) -> Option<SettingValue> {
        let set: Vec<_> = (self.automatic.iter())
            .filter_map(|key| {
                let entry = self.agent.values.get(key)?;
                (entry.source == ValueSource::Global).then_some(())?;
                Some(SettingChange::Set {
                    key: key.clone(),
                    value: entry.value.clone()?,
                })
            })
            .collect();
        rho_sessions::config::unset_value(key, &set)
    }

    /// The value `key` has now; `None` for an unset optional setting.
    pub(super) fn value(
        &self,
        namespace: SettingsNamespace,
        key: &SettingKey,
    ) -> Option<&SettingValue> {
        self.values(namespace).values.get(key)?.value.as_ref()
    }

    /// The root page's category rows: the agent's, in schema order, then
    /// the `tui` client's. A category without settings is left out.
    pub(super) fn category_rows(&self) -> Vec<PickerItem> {
        let agent = self.schema.categories.iter().map(|category| {
            (
                SettingsNamespace::Agent,
                category.id.clone(),
                category.label.clone(),
            )
        });
        let mut tui_categories: Vec<String> = Vec::new();
        for spec in &self.tui_specs {
            if !tui_categories.contains(&spec.category) {
                tui_categories.push(spec.category.clone());
            }
        }
        let tui = tui_categories
            .into_iter()
            .map(|id| (SettingsNamespace::Tui, id.clone(), capitalized(&id)));
        agent
            .chain(tui)
            .filter_map(|(namespace, id, label)| {
                let specs: Vec<_> = self
                    .specs(namespace)
                    .iter()
                    .filter(|spec| spec.category == id)
                    .collect();
                if specs.is_empty() {
                    return None;
                }
                let detail = specs
                    .iter()
                    .map(|spec| spec.label.as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                Some(PickerItem {
                    section: Some("Settings".into()),
                    detail: Some(PickerDetail::Text(format!("{detail}."))),
                    ..PickerItem::new(label, ConfigRow::Category { namespace, id }.encode())
                })
            })
            .collect()
    }

    /// The settings of category `id`, in registry order.
    pub(super) fn keys_in<'a>(
        &'a self,
        namespace: SettingsNamespace,
        id: &'a str,
    ) -> impl Iterator<Item = &'a SettingKey> {
        (self.specs(namespace).iter())
            .filter(move |spec| spec.category == id)
            .map(|spec| &spec.key)
    }

    /// The label a category page shows as its title.
    pub(super) fn category_label(&self, namespace: SettingsNamespace, id: &str) -> String {
        match namespace {
            SettingsNamespace::Agent => self
                .schema
                .categories
                .iter()
                .find(|category| category.id == id)
                .map_or_else(|| capitalized(id), |category| category.label.clone()),
            SettingsNamespace::Tui => capitalized(id),
        }
    }

    /// Category `id`'s setting rows, in registry order, under their
    /// sections. A row's badge is its value; its detail is the help, when
    /// the change applies, and the file's problem with it, if any.
    pub(super) fn setting_rows(&self, namespace: SettingsNamespace, id: &str) -> Vec<PickerItem> {
        let current = self.values(namespace);
        self.specs(namespace)
            .iter()
            .filter(|spec| spec.category == id)
            .map(|spec| {
                let value = current
                    .values
                    .get(&spec.key)
                    .and_then(|entry| entry.value.as_ref());
                let mut detail = spec.help.clone();
                if let Some(when) = applies_suffix(spec.applies) {
                    if !detail.is_empty() {
                        detail.push(' ');
                    }
                    detail.push_str(when);
                }
                for error in current
                    .errors
                    .iter()
                    .filter(|error| error.key.as_ref() == Some(&spec.key))
                {
                    if !detail.is_empty() {
                        detail.push_str("\n\n");
                    }
                    detail.push_str(&format!("The file's value is not used: {}", error.message));
                }
                PickerItem {
                    section: spec.section.clone(),
                    detail: (!detail.is_empty()).then_some(PickerDetail::Text(detail)),
                    badge: Some(selected_badge(self.display_value(spec, value))),
                    selection_verb: Some(match spec.kind {
                        SettingKind::Bool => "toggle",
                        _ => "change",
                    }),
                    space_confirms: matches!(spec.kind, SettingKind::Bool),
                    ..PickerItem::new(
                        spec.label.clone(),
                        ConfigRow::Setting {
                            namespace,
                            key: spec.key.clone(),
                        }
                        .encode(),
                    )
                }
            })
            .collect()
    }

    /// The child page of a choice or model setting: one row per value it
    /// takes, the current one badged, then a reset row once the file sets
    /// it. `None` for other kinds, which change without a page.
    pub(super) fn value_rows(
        &self,
        namespace: SettingsNamespace,
        key: &SettingKey,
    ) -> Option<Vec<PickerItem>> {
        let from_file = (self.values(namespace).values.get(key))
            .is_some_and(|entry| entry.source == ValueSource::Global);
        self.value_rows_at(namespace, key, self.value(namespace, key), from_file)
    }

    /// [`Self::value_rows`] with `current` as the value in force; `is_set`
    /// offers to reset it.
    pub(super) fn value_rows_at(
        &self,
        namespace: SettingsNamespace,
        key: &SettingKey,
        current: Option<&SettingValue>,
        is_set: bool,
    ) -> Option<Vec<PickerItem>> {
        let spec = self.spec(namespace, key)?;
        let set = |value: SettingValue| ConfigRow::Set {
            namespace,
            key: key.clone(),
            value,
        };
        let mut rows: Vec<PickerItem> = match &spec.kind {
            SettingKind::Choice { choices } => choices
                .iter()
                .map(|choice| {
                    let value = SettingValue::Text(choice.value.clone());
                    PickerItem {
                        detail: choice.help.clone().map(PickerDetail::Text),
                        badge: (current == Some(&value)).then(|| selected_badge("current")),
                        ..PickerItem::new(choice.label.clone(), set(value).encode())
                    }
                })
                .collect(),
            SettingKind::Model { runtimes } => {
                let mut rows = Vec::new();
                if runtimes.contains(&ModelRuntime::Rho) {
                    rows.extend(self.models().iter().map(|choice| {
                        let value = SettingValue::Model(ModelSelection::Rho {
                            provider: choice.model.provider.clone(),
                            model: choice.model.model.clone(),
                        });
                        PickerItem {
                            detail: Some(PickerDetail::Text(format!(
                                "{}/{}",
                                choice.model.provider, choice.model.model
                            ))),
                            badge: (current == Some(&value)).then(|| selected_badge("current")),
                            ..PickerItem::new(choice.label.clone(), set(value).encode())
                        }
                    }));
                }
                if runtimes.contains(&ModelRuntime::ClaudeCli) {
                    rows.extend(self.claude_code_rows(current).into_iter().map(
                        |(label, detail, model)| {
                            let value = SettingValue::Model(ModelSelection::ClaudeCli { model });
                            PickerItem {
                                detail: Some(PickerDetail::Text(detail)),
                                badge: (current == Some(&value)).then(|| selected_badge("current")),
                                ..PickerItem::new(label, set(value).encode())
                            }
                        },
                    ));
                }
                rows
            }
            // Bool, integer, and text change in place; `Unknown` cannot.
            _ => return None,
        };
        if is_set {
            let default = self.display_value(spec, spec.default.as_ref());
            rows.push(PickerItem {
                detail: Some(PickerDetail::Text(
                    "Remove the setting from the file, so its default applies.".into(),
                )),
                ..PickerItem::new(
                    format!("Default ({default})"),
                    ConfigRow::Reset {
                        namespace,
                        key: key.clone(),
                    }
                    .encode(),
                )
            });
        }
        Some(rows)
    }

    /// Claude Code's model rows as `(label, detail, model)`: the daemon's
    /// list, its own default first, then `current`'s model when the list
    /// does not name it.
    fn claude_code_rows(
        &self,
        current: Option<&SettingValue>,
    ) -> Vec<(String, String, Option<String>)> {
        let offered = self.listed().map_or(&[][..], |list| &list.claude_cli);
        let mut rows: Vec<_> = offered
            .iter()
            .map(|model| {
                (
                    model.label.clone(),
                    model.detail.clone(),
                    model.model.clone(),
                )
            })
            .collect();
        if let Some(SettingValue::Model(ModelSelection::ClaudeCli { model: Some(model) })) = current
        {
            if !offered
                .iter()
                .any(|offered| offered.model.as_ref() == Some(model))
            {
                rows.push((
                    rho_providers::provider::model_reference(
                        rho_other_agents::claude_runtime::models::CLAUDE_CODE_SOURCE_LABEL,
                        model,
                    ),
                    "Runs on Claude Code.".to_owned(),
                    Some(model.clone()),
                ));
            }
        }
        rows
    }

    /// `value` as a row's badge says it.
    pub(super) fn display_value(&self, spec: &SettingSpec, value: Option<&SettingValue>) -> String {
        rho_sessions::config::setting_value_text(spec, value, &self.automatic, self.models())
    }
}

/// When a change takes effect, as a row's detail ends.
fn applies_suffix(applies: Applies) -> Option<&'static str> {
    match applies {
        Applies::Immediately => None,
        Applies::NextTurn => Some("Applies from the next turn."),
        Applies::NextSession => Some("Applies to new sessions."),
        Applies::Restart => Some("Applies once rho restarts."),
        _ => None,
    }
}

pub(super) fn selected_badge(text: impl Into<String>) -> PickerBadge {
    PickerBadge {
        text: text.into(),
        tone: PickerBadgeTone::Selected,
    }
}

/// `text` with a capital first letter.
pub(super) fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

#[cfg(test)]
#[path = "daemon_settings_tests.rs"]
pub(super) mod tests;
