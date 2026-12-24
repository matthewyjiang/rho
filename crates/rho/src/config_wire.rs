//! Settings as the daemon protocol serves them: the agent schema, the values
//! a document holds, and changes written into a document.
//!
//! An agent change goes through the registry's typed setters, as an edit in
//! Rust would, then the edited config is saved as a diff and loaded again,
//! which runs every check across settings. A client's settings have no Rust
//! type in the daemon, so a small codec reads and writes them by their
//! [`SettingKind`] alone; clients register only plain values.

use std::collections::BTreeMap;

use rho_protocol::{
    ConfigCategory, ConfigRevision, ConfigSchema, ConfigSchemaAnswer, ModelRuntime, ModelSelection,
    SettingChange, SettingEntry, SettingKey, SettingKind, SettingSpec, SettingValue, ValueSource,
};
use rho_providers::reasoning::ReasoningLevel;
use toml_edit::Value;

use super::{
    document::ConfigDocument,
    entries, load,
    registry::{internal_agent_model, set_internal_agent_model, AGENT_SETTINGS},
    setting::{save_settings, AnySetting, ConfigError, ModelSetting},
    ChangeError, Config, ConfigWarning,
};

/// The agent's settings pages, in display order. Every registry row names
/// one of these ids.
const CATEGORIES: [(&str, &str); 7] = [
    ("models", "Models"),
    ("agent", "Agent"),
    ("context", "Context"),
    ("tools", "Tools"),
    ("git", "Git"),
    ("notifications", "Notifications"),
    ("providers", "Providers"),
];

/// Every agent setting, with the pages they sit on and the tables only a
/// hand edit changes.
pub(crate) fn agent_schema() -> ConfigSchemaAnswer {
    let keys = |named: fn(&dyn AnySetting<Config>) -> bool| {
        (AGENT_SETTINGS.iter())
            .filter(|setting| named(**setting))
            .map(|setting| SettingKey::new(setting.key()))
            .collect()
    };
    let schema = ConfigSchema {
        categories: CATEGORIES
            .iter()
            .map(|(id, label)| ConfigCategory {
                id: (*id).into(),
                label: (*label).into(),
            })
            .collect(),
        settings: AGENT_SETTINGS
            .iter()
            .map(|setting| setting.spec())
            .collect(),
        file_only: load::file_only_tables(),
    };
    let mut answer = ConfigSchemaAnswer::new(schema, keys(|setting| setting.takes_unlimited()));
    answer.automatic = keys(|setting| setting.is_automatic());
    answer
}

/// What this rho uses for the agent setting `key` when it is unset beside
/// what `beside` sets; `None` when that is not one value.
pub(crate) fn unset_value(key: &SettingKey, beside: &[SettingChange]) -> Option<SettingValue> {
    let setting_of =
        |key: &SettingKey| (AGENT_SETTINGS.iter()).find(|setting| setting.key() == key.as_str());
    let mut config = Config::default();
    for change in beside.iter().filter(|change| change.key() != key) {
        if let SettingChange::Set { key, value } = change {
            setting_of(key)?.change(&mut config, Some(value)).ok()?;
        }
    }
    setting_of(key)?.wire_value(&config)
}

/// The agent settings `config` holds, each marked as set by `doc` or
/// defaulted.
pub(crate) fn agent_values(
    doc: &ConfigDocument,
    config: &Config,
) -> BTreeMap<SettingKey, SettingEntry> {
    AGENT_SETTINGS
        .iter()
        .map(|setting| {
            let key = SettingKey::new(setting.key());
            let entry = SettingEntry {
                value: setting.wire_value(config),
                source: if setting.is_set(doc) {
                    ValueSource::Global
                } else {
                    ValueSource::Default
                },
            };
            (key, entry)
        })
        .collect()
}

/// The revision of the agent settings `doc` itself holds: every leaf a
/// setting owns, with the TOML value it holds, before the loader resolves
/// aliases or providers. So it moves when a key a settings write could
/// change does, `values` or not, such as a model's `auth`; never for the
/// tables `rho/config/table/set` writes, not even an alias that moves what
/// an `@alias` model resolves to, nor for comments, formatting or key
/// order.
pub(crate) fn agent_revision(doc: &ConfigDocument) -> ConfigRevision {
    let keys: BTreeMap<String, serde_json::Value> = doc
        .leaf_paths()
        .into_iter()
        .filter(|path| AGENT_SETTINGS.iter().any(|setting| setting.owns(path)))
        .filter_map(|path| {
            let path: Vec<&str> = path.iter().map(String::as_str).collect();
            let item = doc.get_at(&path)?;
            Some((entries::dotted_key(&path), entries::to_json(item)))
        })
        .collect();
    entries::revision(&keys)
}

/// Applies protocol `changes`, in order, to the agent settings `doc`
/// holds: each through its registry setter, as a typed edit would, then
/// every setting that changed written back leaf by leaf, keeping the rest
/// of the file. A set writes its value even when it is the default; a reset
/// removes the key. A file that does not load is repaired when the changes
/// replace every key it fails on. Returns the config `doc` now loads as.
pub(crate) fn apply_agent_changes(
    doc: &mut ConfigDocument,
    changes: &[SettingChange],
) -> Result<(Config, Vec<ConfigWarning>), ChangeError> {
    let mut changed = Vec::new();
    let mut errors = Vec::new();
    for change in changes {
        let key = change.key();
        match AGENT_SETTINGS
            .iter()
            .find(|setting| setting.key() == key.as_str())
        {
            None => errors.push(ConfigError::at(key.as_str(), "no such setting")),
            Some(setting) => match setting.changed_through() {
                Some(method) => errors.push(ConfigError::at(
                    key.as_str(),
                    format!("change it with {method}"),
                )),
                None => changed.push((*setting, change)),
            },
        }
    }
    let mut edited = loadable_base(doc, &changed)?;
    let (before, _) = load::resolve(&edited).map_err(ChangeError::FileInvalid)?;
    let mut after = before.clone();
    for (setting, change) in &changed {
        let value = match change {
            SettingChange::Set { value, .. } => Some(value),
            SettingChange::Reset { .. } => None,
        };
        if let Err(message) = setting
            .change(&mut after, value)
            .and_then(|()| holds_set_model(setting.key(), value, &after))
        {
            errors.push(ConfigError::at(setting.key(), message));
        }
    }
    // Auto runs only with a classifier model: a session opened on it would
    // fail. Checked only when these changes make it so, so a change
    // elsewhere still saves on a file already in that state.
    let auto_without_classifier = |config: &Config| {
        config.permission_mode == crate::permission::PermissionMode::Auto
            && config
                .internal_agent_model(crate::agent::PERMISSION_CLASSIFIER_AGENT_ID)
                .is_none()
    };
    if auto_without_classifier(&after) && !auto_without_classifier(&before) {
        errors.push(ConfigError::at(
            "behavior.permission_mode",
            "auto needs a permission classifier model; choose one first",
        ));
    }
    if !errors.is_empty() {
        return Err(ChangeError::Refused(errors));
    }
    // Setters reach past their own setting, such as a model change moving
    // its auth, so every setting that differs is saved; internal agents
    // by their own rows, leaving the rest of `[internal_agents]` as written.
    save_settings(AGENT_SETTINGS, &before, &after, &mut edited);
    for (setting, change) in &changed {
        match change {
            SettingChange::Set { .. } => setting.write(&after, &mut edited),
            SettingChange::Reset { .. } => setting.remove(&mut edited),
        }
    }
    let resolved = load::resolve(&edited).map_err(ChangeError::Refused)?;
    *doc = edited;
    Ok(resolved)
}

/// Applies the typed `edit` to the config `doc` loads as, then writes back
/// only what it changed, keeping the rest of the file: [`Config::edit`]
/// for a caller that holds the document, such as the daemon's settings
/// store. Returns the edit's value and the config `doc` now loads as;
/// `doc` is left as it was when the file or the edited config does not
/// load.
pub(crate) fn apply_config_edit<T>(
    doc: &mut ConfigDocument,
    edit: impl FnOnce(&mut Config) -> T,
) -> Result<(T, (Config, Vec<ConfigWarning>)), ChangeError> {
    let (before, _) = load::resolve(doc).map_err(ChangeError::FileInvalid)?;
    let mut after = before.clone();
    let value = edit(&mut after);
    let mut edited = doc.clone();
    load::save_diff(&before, &after, &mut edited)
        .map_err(|error| ChangeError::Refused(vec![ConfigError::unkeyed(format!("{error:#}"))]))?;
    let resolved = load::resolve(&edited).map_err(ChangeError::Refused)?;
    *doc = edited;
    Ok((value, resolved))
}

/// Agent `id`'s `[internal_agents]` model, as `rho/config/get` reads a
/// model setting: an `@alias` model keeps its alias.
pub(crate) fn internal_agent_selection(config: &Config, id: &str) -> Option<ModelSelection> {
    internal_agent_model(config, id).map(|model| model.selection())
}

/// Replaces agent `id`'s `[internal_agents]` entry with `selection` and
/// `reasoning`, fitted to the levels the model takes, or removes it for no
/// `selection`. Set as `rho/config/set` sets the advisor's model, a Rho
/// model keeps the entry's auth while the provider stays.
pub(crate) fn set_internal_agent_override(
    config: &mut Config,
    id: &str,
    selection: Option<&ModelSelection>,
    reasoning: Option<ReasoningLevel>,
) {
    let current = internal_agent_model(config, id);
    let model =
        selection.map(|selection| ModelSetting::from_selection(selection, current.as_ref()));
    set_internal_agent_model(config, id, model);
    if let Some(entry) = config.internal_agents.get_mut(id) {
        entry.reasoning = crate::agent::fit_internal_agent_reasoning(entry, reasoning);
    }
}

/// Refuses a conversation model `value` set on `after` that loading would
/// unset: one may leave its provider for an `@alias` to name, which only
/// loading resolves.
fn holds_set_model(key: &str, value: Option<&SettingValue>, after: &Config) -> Result<(), String> {
    if key != rho_protocol::methods::CONVERSATION_MODEL || value.is_none() {
        return Ok(());
    }
    let mut resolved = after.clone();
    match resolved.resolve_model_alias() {
        Ok(()) if resolved.conversation_model.is_some() => Ok(()),
        _ => Err("cannot hold that value; set the setting it belongs to first".into()),
    }
}

/// `doc`, or a copy without the values it fails to load on when `changed`
/// replaces every one of them, so a change can repair a hand edit.
fn loadable_base(
    doc: &ConfigDocument,
    changed: &[(&dyn AnySetting<Config>, &SettingChange)],
) -> Result<ConfigDocument, ChangeError> {
    let Err(errors) = load::resolve(doc) else {
        return Ok(doc.clone());
    };
    let replaced = |error: &ConfigError| {
        let key = error.key.as_deref()?;
        changed
            .iter()
            .map(|(setting, _)| *setting)
            .find(|setting| key == setting.key() || key.starts_with(&format!("{}.", setting.key())))
    };
    let mut base = doc.clone();
    for error in &errors {
        let Some(setting) = replaced(error) else {
            return Err(ChangeError::FileInvalid(errors));
        };
        setting.remove(&mut base);
    }
    Ok(base)
}

/// The values `doc` holds for `specs`, defaults for the ones it leaves
/// unset, and one error per value it holds that its spec refuses, which
/// then reads as its default.
pub(crate) fn spec_values(
    doc: &ConfigDocument,
    specs: &[SettingSpec],
) -> (BTreeMap<SettingKey, SettingEntry>, Vec<ConfigError>) {
    let mut errors = Vec::new();
    let values = specs
        .iter()
        .map(|spec| {
            let entry = match read(doc, spec.key.as_str(), &spec.kind) {
                Ok(Some(value)) => SettingEntry {
                    value: Some(value),
                    source: ValueSource::Global,
                },
                Ok(None) => default_entry(spec),
                Err(message) => {
                    let path = spec.key.as_str().split('.').collect::<Vec<_>>();
                    errors.push(ConfigError::at(
                        spec.key.as_str(),
                        doc.placed(&path, message),
                    ));
                    default_entry(spec)
                }
            };
            (spec.key.clone(), entry)
        })
        .collect();
    (values, errors)
}

fn default_entry(spec: &SettingSpec) -> SettingEntry {
    SettingEntry {
        value: spec.default.clone(),
        source: ValueSource::Default,
    }
}

/// Writes every change into a client's `doc`, each by its setting in
/// `specs`, or reports every change it refuses: an unknown key, or a value
/// its setting does not take.
pub(crate) fn write_changes(
    doc: &mut ConfigDocument,
    specs: &[SettingSpec],
    changes: &[SettingChange],
) -> Result<(), Vec<ConfigError>> {
    let mut errors = Vec::new();
    for change in changes {
        let key = change.key();
        let Some(spec) = specs.iter().find(|spec| &spec.key == key) else {
            errors.push(ConfigError::at(key.as_str(), "no such setting"));
            continue;
        };
        match change {
            SettingChange::Set { value, .. } => {
                if let Err(message) = write(doc, key.as_str(), &spec.kind, value) {
                    errors.push(ConfigError::at(key.as_str(), message));
                }
            }
            SettingChange::Reset { .. } => doc.remove(key.as_str()),
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

/// Why a client's settings cannot be stored, or `None` when they can: each
/// takes a plain value, its key is a dotted path of bare TOML keys no other
/// setting uses or lies under, its default is a value its kind takes, and
/// it is not `read_only`, since no other method would change it.
pub(crate) fn client_specs_problem(specs: &[SettingSpec]) -> Option<String> {
    for (index, spec) in specs.iter().enumerate() {
        let key = spec.key.as_str();
        let bare = |segment: &str| {
            !segment.is_empty()
                && segment
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
        };
        if !key.split('.').all(bare) {
            return Some(format!(
                "setting key `{key}` must be dotted letters, digits, `_`, or `-`"
            ));
        }
        if matches!(spec.kind, SettingKind::Model { .. } | SettingKind::Unknown) {
            return Some(format!(
                "setting `{key}` must be a bool, choice, integer, or text setting"
            ));
        }
        if !default_fits_kind(spec) {
            return Some(format!("setting `{key}` has a default its kind refuses"));
        }
        if spec.read_only {
            return Some(format!(
                "setting `{key}` cannot be read-only: only rho/config/set changes a client's settings"
            ));
        }
        let overlaps = |other: &SettingSpec| {
            let other = other.key.as_str();
            other == key
                || other.starts_with(&format!("{key}."))
                || key.starts_with(&format!("{other}."))
        };
        if specs[..index].iter().any(overlaps) {
            return Some(format!("setting key `{key}` repeats or nests another key"));
        }
    }
    None
}

/// The value `doc` holds at `key`, read as `kind`; `None` when unset.
fn read(
    doc: &ConfigDocument,
    key: &str,
    kind: &SettingKind,
) -> Result<Option<SettingValue>, String> {
    let Some(item) = doc.get(key) else {
        return Ok(None);
    };
    let value = item
        .as_value()
        .ok_or_else(|| "must be a value, not a table".to_owned())?;
    check(kind, &plain(value)?).map(Some)
}

/// `value` as the protocol value of its TOML type.
fn plain(value: &Value) -> Result<SettingValue, String> {
    match value {
        Value::Boolean(flag) => Ok(SettingValue::Bool(*flag.value())),
        Value::String(text) => Ok(SettingValue::Text(text.value().clone())),
        Value::Integer(number) => u64::try_from(*number.value())
            .map(SettingValue::Integer)
            .map_err(|_| "must not be negative".to_owned()),
        _ => Err("must be true, false, a number, or a string".to_owned()),
    }
}

/// `value` if `kind` takes it, else why not.
fn check(kind: &SettingKind, value: &SettingValue) -> Result<SettingValue, String> {
    match (kind, value) {
        (SettingKind::Bool, SettingValue::Bool(_)) | (SettingKind::Text, SettingValue::Text(_)) => {
        }
        (SettingKind::Integer { min, max, .. }, SettingValue::Integer(number)) => {
            if number < min {
                return Err(format!("must be at least {min}"));
            }
            if let Some(max) = max.filter(|max| number > max) {
                return Err(format!("must be at most {max}"));
            }
            if i64::try_from(*number).is_err() {
                return Err(format!("must be at most {}", i64::MAX));
            }
        }
        (SettingKind::Choice { choices }, SettingValue::Text(text)) => {
            if !choices.iter().any(|choice| &choice.value == text) {
                let expected = choices
                    .iter()
                    .map(|choice| choice.value.as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                return Err(format!("must be one of {expected}"));
            }
        }
        (SettingKind::Model { runtimes }, SettingValue::Model(selection)) => {
            let runtime = match selection {
                ModelSelection::Rho { .. } => ModelRuntime::Rho,
                ModelSelection::ClaudeCli { .. } => ModelRuntime::ClaudeCli,
            };
            if !runtimes.contains(&runtime) {
                return Err("does not run on that runtime".into());
            }
        }
        (kind, _) => return Err(format!("takes {}", kind_name(kind))),
    }
    Ok(value.clone())
}

fn kind_name(kind: &SettingKind) -> &'static str {
    match kind {
        SettingKind::Bool => "true or false",
        SettingKind::Choice { .. } => "one of its choices",
        SettingKind::Integer { .. } => "a whole number",
        SettingKind::Text => "text",
        SettingKind::Model { .. } => "a model",
        _ => "a kind this daemon does not know",
    }
}

/// Writes `value` at `key` if `kind` takes it.
fn write(
    doc: &mut ConfigDocument,
    key: &str,
    kind: &SettingKind,
    value: &SettingValue,
) -> Result<(), String> {
    match check(kind, value)? {
        SettingValue::Bool(flag) => doc.set_value(key, Value::from(flag)),
        SettingValue::Text(text) => doc.set_value(key, Value::from(text)),
        SettingValue::Integer(number) => doc.set_value(
            key,
            Value::from(i64::try_from(number).expect("check bounds integers to i64")),
        ),
        // Clients register no model settings, and agent changes take the
        // typed path.
        SettingValue::Model(_) => return Err("takes a plain value, not a model".into()),
    }
    Ok(())
}

/// Whether a spec's default is a value its own kind accepts, so a declared
/// range or choice list cannot reject the setting's own default.
pub(crate) fn default_fits_kind(spec: &SettingSpec) -> bool {
    spec.default
        .as_ref()
        .is_none_or(|value| check(&spec.kind, value).is_ok())
}

#[cfg(test)]
#[path = "config_wire_tests.rs"]
mod tests;
