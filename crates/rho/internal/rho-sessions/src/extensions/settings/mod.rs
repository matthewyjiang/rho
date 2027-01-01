//! Only overrides live in the user's home. The script and grant are never
//! edited here; the same validation drives review, edits and command snapshots.
mod declaration;
pub(super) use declaration::declarations;

use crate::toml_text::document;
use anyhow::{bail, ensure, Context, Result};
use rho_protocol::{
    ExtensionSetting, ExtensionSettingValue as Value, ExtensionSettings, ExtensionsSetSettingParams,
};
use sha2::{Digest, Sha256};
use std::{collections::HashSet, path::Path};
use toml_edit::Item;

use super::Entry;

fn read(path: &Path) -> Result<Option<String>> {
    if !path.try_exists()? {
        return Ok(None);
    }
    super::inventory::read_text(path, "settings").map(Some)
}

fn decode(field: &ExtensionSetting, item: &Item) -> Result<Value> {
    match &field.default {
        Value::Bool(_) => Ok(Value::Bool(item.as_bool().context("needs true or false")?)),
        Value::Int(_) => Ok(Value::Int(
            item.as_integer().context("needs a whole number")?,
        )),
        Value::String(_) => {
            let text = item.as_str().context("needs text")?;
            ensure!(
                field.choices.is_empty() || field.choices.iter().any(|v| v == text),
                "choose one of: {:?}",
                field.choices
            );
            Ok(Value::String(text.to_owned()))
        }
        _ => bail!("unsupported extension setting type"),
    }
}

// Show scalar mistakes only in the settings view, never in runtime diagnostics.
fn found(item: &Item) -> String {
    match item.as_value() {
        Some(toml_edit::Value::String(text)) => format!("{:?}", text.value()),
        Some(toml_edit::Value::Integer(n)) => n.value().to_string(),
        Some(toml_edit::Value::Boolean(b)) => b.value().to_string(),
        Some(toml_edit::Value::Float(n)) => n.value().to_string(),
        Some(toml_edit::Value::Datetime(_)) => "a date or time".into(),
        Some(toml_edit::Value::Array(_)) => "a list".into(),
        None if item.is_array_of_tables() => "a list".into(),
        Some(toml_edit::Value::InlineTable(_)) | None => "a table".into(),
    }
}

fn revision(entry: &Entry, raw: Option<&str>) -> Result<String> {
    let mut digest = Sha256::new();
    digest.update(entry.revision.as_deref().context("invalid extension")?);
    if let Some(text) = raw {
        digest.update(Sha256::digest(text.as_bytes()));
    }
    Ok(hex::encode(digest.finalize()))
}

pub(super) fn inspect(entry: &Entry) -> Option<ExtensionSettings> {
    let fields = &entry.definition.as_ref()?.settings;
    let path = &entry.settings_path;
    let raw = read(path);
    if fields.is_empty() && matches!(raw, Ok(None)) {
        return None;
    }
    let mut settings = ExtensionSettings::new(
        path.to_string_lossy().into_owned().into(),
        String::new(),
        fields.clone(),
    );
    match raw.and_then(|raw| {
        settings.revision = revision(entry, raw.as_deref())?;
        document(raw.as_deref().unwrap_or_default()).map_err(Into::into)
    }) {
        Ok(doc) => {
            for field in &mut settings.fields {
                if let Some(item) = doc.get(&field.name) {
                    match decode(field, item) {
                        Ok(value) => field.value = Some(value),
                        Err(error) => field.error = Some(format!("is {}, {error}", found(item))),
                    }
                }
            }
            let names: HashSet<_> = fields.iter().map(|f| f.name.as_str()).collect();
            settings.unused = doc
                .iter()
                .filter(|(key, _)| !names.contains(*key))
                .map(|(key, _)| key.to_owned())
                .collect();
        }
        Err(error) => settings.error = Some(format!("could not read extension settings: {error}")),
    }
    Some(settings)
}

pub(super) type Snapshot = Vec<(String, Value)>;

pub(super) fn snapshot(fields: &[ExtensionSetting], path: Option<&Path>) -> Result<Snapshot> {
    if fields.is_empty() {
        return Ok(Vec::new());
    }
    let raw = path.map(read).transpose()?.flatten();
    let doc = document(raw.as_deref().unwrap_or_default())?;
    fields
        .iter()
        .map(|field| {
            let value = match doc.get(&field.name) {
                Some(item) => decode(field, item).map_err(|error| {
                    anyhow::anyhow!("invalid extension setting {:?}: {error}", field.name)
                })?,
                None => field.default.clone(),
            };
            Ok((field.name.clone(), value))
        })
        .collect()
}

pub(super) fn save(entry: &Entry, params: ExtensionsSetSettingParams) -> Result<()> {
    let path = &entry.settings_path;
    let _lock = crate::edit_lock::acquire_edit_lock(path)?;
    let raw = read(path)?;
    ensure!(
        entry.revision.as_deref() == Some(entry.current_revision()?.as_str())
            && revision(entry, raw.as_deref())? == params.revision,
        "extension settings changed while you were editing them; open Settings again"
    );
    let field = entry
        .definition
        .as_ref()
        .context("invalid extension")?
        .settings
        .iter()
        .find(|f| f.name == params.key)
        .with_context(|| format!("unknown extension setting {:?}", params.key))?;
    let mut doc = document(raw.as_deref().unwrap_or_default())?;
    if let Some(value) = params.value.filter(|v| v != &field.default) {
        let item = match value {
            Value::Bool(v) => toml_edit::value(v),
            Value::Int(v) => toml_edit::value(v),
            Value::String(v) => toml_edit::value(v),
            _ => bail!("unsupported extension setting type"),
        };
        decode(field, &item)?;
        doc.insert(&params.key, item);
    } else {
        doc.remove(&params.key);
    }
    let text = doc.to_string();
    let limit = crate::starlark_limits::EngineLimits::default().max_heap_bytes;
    ensure!(
        text.len() <= limit,
        "extension settings exceed {limit} bytes: {}",
        text.len()
    );
    rho_atomic_file::write_bytes_atomically(path, text.as_bytes())?;
    Ok(())
}
