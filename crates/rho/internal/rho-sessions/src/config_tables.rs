//! The tables `rho/config/table/*` edits entry by entry: provider profiles,
//! model aliases, favorite models, and forges. This module says where each table
//! keeps its entries in `config.toml` and how a put is checked: the entry is
//! decoded with the serde type the loader reads it with, then the whole file
//! is loaded ([`entries::load_edited`]) before anything is saved.

use std::collections::BTreeMap;

use rho_protocol::{ConfigRevision, ConfigTable, TableChange, TableEntry};
use rho_providers::model::favorites::{
    favorite_model_from_value, favorite_model_values, normalized_favorite_models, FavoriteModel,
};
use serde_json::Value as Json;
use toml_edit::{Array, Item, Value};

use super::{
    document::decode_table,
    entries::{self, ChangeError},
    provider_config::{PartialBedrockConfig, PartialEndpointConfig},
    Config, ConfigDocument, ConfigError, ConfigWarning,
};
use crate::model_aliases::ModelAliases;
use rho_pull_requests::{ForgeConfig, ForgeHost};

/// A table `rho/config/table/*` edits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditableTable {
    /// `[providers.ollama]` by `ollama`, `[providers.aws-bedrock]` (its AWS
    /// profile and region) by `aws-bedrock`, and each
    /// `[providers.custom.<name>]` by its name.
    Providers,
    /// `[model.aliases]`, each alias's target string by its name.
    ModelAliases,
    /// `model.favorite_models`, each reference in list order, with no value.
    FavoriteModels,
    RuntimeDefaults,
    /// `[forges]`, each entry by its host.
    Forges,
}

const PROVIDERS: &str = "providers";
const OLLAMA: &str = "ollama";
const AWS_BEDROCK: &str = "aws-bedrock";
/// The built-in providers with an entry of their own in the table.
const BUILTIN_ENTRIES: [&str; 2] = [OLLAMA, AWS_BEDROCK];
const CUSTOM_PROVIDERS: [&str; 2] = [PROVIDERS, "custom"];
const ALIASES: [&str; 2] = ["model", "aliases"];
const RUNTIME_DEFAULTS: [&str; 1] = ["runtime_defaults"];
const FORGES: [&str; 1] = ["forges"];
const FAVORITES: [&str; 2] = ["model", "favorite_models"];

impl EditableTable {
    /// The table the protocol names, or `None` for one this daemon does not
    /// know.
    pub fn from_wire(table: ConfigTable) -> Option<Self> {
        match table {
            ConfigTable::Providers => Some(Self::Providers),
            ConfigTable::ModelAliases => Some(Self::ModelAliases),
            ConfigTable::FavoriteModels => Some(Self::FavoriteModels),
            ConfigTable::RuntimeDefaults => Some(Self::RuntimeDefaults),
            ConfigTable::Forges => Some(Self::Forges),
            _ => None,
        }
    }

    /// How errors name entry `key`: its key in `config.toml`, or for a
    /// favorite the list and the reference.
    fn label(self, key: &str) -> String {
        match self {
            Self::FavoriteModels => format!("{}[{}]", FAVORITES.join("."), Json::from(key)),
            Self::Providers | Self::ModelAliases | Self::RuntimeDefaults | Self::Forges => {
                entries::dotted_key(&self.entry_path(key))
            }
        }
    }

    /// The key path of entry `key`. Favorites are values of one list, which
    /// is their path.
    fn entry_path(self, key: &str) -> Vec<&str> {
        match self {
            Self::Providers if key == OLLAMA => vec![PROVIDERS, OLLAMA],
            Self::Providers if key == AWS_BEDROCK => vec![PROVIDERS, AWS_BEDROCK],
            Self::Providers => entries::entry_path(&CUSTOM_PROVIDERS, key),
            Self::ModelAliases => entries::entry_path(&ALIASES, key),
            Self::RuntimeDefaults => entries::entry_path(&RUNTIME_DEFAULTS, key),
            Self::Forges => entries::entry_path(&FORGES, key),
            Self::FavoriteModels => FAVORITES.to_vec(),
        }
    }
}

/// The entries of `table` that `doc` holds, and their revision: provider
/// profiles, aliases and forges by key, favorites in list order as the loader reads
/// them.
pub fn read_table(doc: &ConfigDocument, table: EditableTable) -> (ConfigRevision, Vec<TableEntry>) {
    let entries = table_entries(doc, table);
    (entries::revision(&entries), entries)
}

/// The revision [`read_table`] gives `table` as `doc` holds it.
pub fn table_revision(doc: &ConfigDocument, table: EditableTable) -> ConfigRevision {
    read_table(doc, table).0
}

fn table_entries(doc: &ConfigDocument, table: EditableTable) -> Vec<TableEntry> {
    let keyed = |entries: BTreeMap<String, Json>| {
        entries
            .into_iter()
            .map(|(key, value)| TableEntry::new(key, value))
            .collect()
    };
    match table {
        EditableTable::Providers => {
            // A custom table named after a built-in provider is shadowed by
            // it, and its name would read as the built-in's own entry, such
            // as `[providers.ollama]`.
            let mut providers = entries::keyed_entries(doc, &CUSTOM_PROVIDERS);
            providers.retain(|name, _| !is_builtin_provider(name));
            for builtin in BUILTIN_ENTRIES {
                if let Some(entry) = doc.get_at(&[PROVIDERS, builtin]) {
                    providers.insert(builtin.to_owned(), entries::to_json(entry));
                }
            }
            keyed(providers)
        }
        EditableTable::ModelAliases => keyed(entries::keyed_entries(doc, &ALIASES)),
        EditableTable::RuntimeDefaults => keyed(entries::keyed_entries(doc, &RUNTIME_DEFAULTS)),
        EditableTable::Forges => keyed(entries::keyed_entries(doc, &FORGES)),
        EditableTable::FavoriteModels => favorite_model_values(&favorites(doc))
            .into_iter()
            .map(|key| TableEntry::new(key, Json::Null))
            .collect(),
    }
}

/// Applies `changes`, in order, to `table` in `doc`. Every change lands or
/// none does: an entry its loader refuses, a remove of an entry the table
/// lacks, or a file that would not load leaves `doc` as it was. Returns the
/// config `doc` now loads as.
pub fn apply_table_changes(
    doc: &mut ConfigDocument,
    table: EditableTable,
    changes: &[TableChange],
) -> Result<(Config, Vec<ConfigWarning>), ChangeError> {
    let mut edited = doc.clone();
    let mut errors = Vec::new();
    let mut failed = Vec::new();
    for change in changes {
        // A later change to an entry that failed would fail for that reason.
        if failed.contains(&change.key()) {
            continue;
        }
        if let Err(message) = apply(&mut edited, table, change) {
            errors.push(ConfigError::at(table.label(change.key()), message));
            failed.push(change.key());
        }
    }
    if !errors.is_empty() {
        return Err(ChangeError::Refused(errors));
    }
    let changed = changes
        .iter()
        .map(|change| table.entry_path(change.key()))
        .collect::<Vec<_>>();
    let loaded = entries::load_edited(doc, &edited, &changed)?;
    *doc = edited;
    Ok(loaded)
}

fn apply(
    doc: &mut ConfigDocument,
    table: EditableTable,
    change: &TableChange,
) -> Result<(), String> {
    match (table, change) {
        (EditableTable::Providers, TableChange::Put { key, .. } | TableChange::Remove { key })
            if !BUILTIN_ENTRIES.contains(&key.as_str()) && is_builtin_provider(key) =>
        {
            Err(format!(
                "`{key}` is a built-in provider, which only `ollama` and `aws-bedrock` have a profile for; name a custom provider something else"
            ))
        }
        (EditableTable::Providers, TableChange::Put { key, value }) if key == AWS_BEDROCK => {
            let item = entries::to_item(value)?;
            decode_table::<PartialBedrockConfig>(&item)?.resolve_form()?;
            doc.set_item_at(&table.entry_path(key), Some(item));
            Ok(())
        }
        (EditableTable::Providers, TableChange::Put { key, value }) => {
            let item = entries::to_item(value)?;
            decode_table::<PartialEndpointConfig>(&item)?;
            doc.set_item_at(&table.entry_path(key), Some(item));
            Ok(())
        }
        (EditableTable::ModelAliases, TableChange::Put { key, value }) => {
            let target = value
                .as_str()
                .ok_or("must be a model reference, such as \"openai/gpt-5-mini\"")?;
            ModelAliases::from_entries(BTreeMap::from([(key.to_owned(), target.to_owned())]))?;
            doc.set_item_at(
                &table.entry_path(key),
                Some(Item::Value(Value::from(target))),
            );
            Ok(())
        }
        (EditableTable::RuntimeDefaults, TableChange::Put { key, value }) => {
            let item = entries::to_item(value)?;
            let path = table.entry_path(key);
            // A malformed entry can still be replaced, but none of its fields
            // qualify as unchanged.
            let previous = doc.get_at(&path).and_then(|old| decode_table(old).ok());
            decode_table::<super::RuntimeDefaults>(&item)?.check_edit(key, previous.as_ref())?;
            doc.set_item_at(&path, Some(item));
            Ok(())
        }
        (EditableTable::Forges, TableChange::Put { key, value }) => {
            let item = entries::to_item(value)?;
            let host = ForgeHost::try_from(key.to_owned())?;
            decode_table::<ForgeConfig>(&item)?.may_serve(&host)?;
            doc.set_item_at(&table.entry_path(key), Some(item));
            Ok(())
        }
        (
            EditableTable::Providers | EditableTable::ModelAliases | EditableTable::RuntimeDefaults | EditableTable::Forges,
            TableChange::Remove { key },
        ) => {
            let path = table.entry_path(key);
            doc.get_at(&path).ok_or_else(no_such_entry)?;
            doc.remove_at(&path);
            Ok(())
        }
        (EditableTable::FavoriteModels, TableChange::Put { key, value }) => {
            put_favorite(doc, key, value)
        }
        (EditableTable::FavoriteModels, TableChange::Remove { key }) => remove_favorite(doc, key),
    }
}

/// The favorites the list holds, as the loader reads them: each in its
/// canonical form, in list order, once.
fn favorites(doc: &ConfigDocument) -> Vec<FavoriteModel> {
    let listed = doc
        .get_at(&FAVORITES)
        .and_then(Item::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect::<Vec<_>>();
    normalized_favorite_models(&listed)
}

/// Whether the list value `listed` is `favorite`, however it is spelled.
fn lists(listed: &Value, favorite: &FavoriteModel) -> bool {
    listed
        .as_str()
        .and_then(favorite_model_from_value)
        .is_some_and(|listed| listed.matches(&favorite.provider, &favorite.model))
}

/// Adds `key` last, in its canonical form, unless the list holds it, which
/// keeps its place. The rest of the list stays as written.
fn put_favorite(doc: &mut ConfigDocument, key: &str, value: &Json) -> Result<(), String> {
    if !value.is_null() {
        return Err("a favorite has no value; send null".to_owned());
    }
    let favorite = favorite_model_from_value(key)
        .ok_or("must be a provider/model reference, such as \"openai/gpt-5.5\"")?;
    match doc.get_at_mut(&FAVORITES).and_then(Item::as_array_mut) {
        Some(list) if list.iter().any(|listed| lists(listed, &favorite)) => {}
        Some(list) => list.push(favorite.value()),
        None => {
            let list = Array::from_iter([favorite.value()]);
            doc.set_item_at(&FAVORITES, Some(Item::Value(Value::Array(list))));
        }
    }
    Ok(())
}

/// Removes every copy of `key`, however each is spelled, and the list once
/// it is empty.
fn remove_favorite(doc: &mut ConfigDocument, key: &str) -> Result<(), String> {
    let favorite = favorite_model_from_value(key).ok_or_else(no_such_entry)?;
    let list = doc
        .get_at_mut(&FAVORITES)
        .and_then(Item::as_array_mut)
        .filter(|list| list.iter().any(|listed| lists(listed, &favorite)))
        .ok_or_else(no_such_entry)?;
    list.retain(|listed| !lists(listed, &favorite));
    if list.is_empty() {
        doc.remove_at(&FAVORITES);
    }
    Ok(())
}

/// Whether `name` is a built-in provider's. The providers table lists no
/// custom table by such a name, and takes none.
fn is_builtin_provider(name: &str) -> bool {
    rho_providers::provider::builtin_providers()
        .iter()
        .any(|builtin| builtin.name == name)
}

fn no_such_entry() -> String {
    "no such entry".to_owned()
}

#[cfg(test)]
#[path = "config_tables_tests.rs"]
mod tests;
