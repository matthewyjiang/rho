//! The model setting type: a model table's `runtime`, `provider`, `model`,
//! and `auth` leaves, read, written, and carried over the protocol.

use std::collections::BTreeMap;

use rho_protocol::{ModelRuntime, SettingKind, SettingValue};
use toml_edit::Value;

use super::{path_starts_with, read_string, takes, SettingType};
use crate::{config::document::ConfigDocument, model_aliases::ModelAliases};

/// The runtimes a model setting may pick.
pub(crate) struct ModelSpec {
    pub(crate) runtimes: &'static [ModelRuntime],
}

/// The model a model setting holds: the `runtime`, `provider`, `model`, and
/// `auth` leaves of its table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ModelSetting {
    Rho {
        provider: String,
        /// A concrete model id, or `@alias`.
        model: String,
        /// The auth someone chose; `None` leaves it out of the file, for
        /// the loader to fill in from the provider.
        auth: Option<String>,
    },
    ClaudeCli {
        model: Option<String>,
    },
}

/// The keys of a model table that hold the model itself.
pub(crate) const MODEL_LEAVES: [&str; 4] = ["runtime", "provider", "model", "auth"];

fn read_model(
    doc: &ConfigDocument,
    key: &str,
    spec: &ModelSpec,
) -> Result<Option<ModelSetting>, String> {
    if doc.get(key).is_some_and(|item| !item.is_table_like()) {
        return Err("must be a table with provider and model keys".into());
    }
    let leaf = |name: &str| {
        read_string(doc, &format!("{key}.{name}")).map_err(|reason| format!("{name} {reason}"))
    };
    let (runtime, provider, model, auth) = (
        leaf("runtime")?,
        leaf("provider")?,
        leaf("model")?,
        leaf("auth")?,
    );
    if runtime.is_none() && provider.is_none() && model.is_none() && auth.is_none() {
        return Ok(None);
    }
    let runtime_allowed = |runtime: ModelRuntime| spec.runtimes.contains(&runtime);
    match runtime.as_deref().unwrap_or(crate::config::RHO_RUNTIME_KEY) {
        crate::config::RHO_RUNTIME_KEY if runtime_allowed(ModelRuntime::Rho) => {
            // No default fills a leaf the table leaves out (see
            // `ConversationModelSetting`).
            Ok(Some(ModelSetting::Rho {
                provider: provider.unwrap_or_default(),
                model: model.unwrap_or_default(),
                auth,
            }))
        }
        crate::config::CLAUDE_CLI_RUNTIME_KEY if runtime_allowed(ModelRuntime::ClaudeCli) => {
            if provider.is_some() || auth.is_some() {
                return Err(format!(
                    "runtime {} takes no provider or auth",
                    crate::config::CLAUDE_CLI_RUNTIME_KEY
                ));
            }
            Ok(Some(ModelSetting::ClaudeCli { model }))
        }
        _ => {
            let expected = spec
                .runtimes
                .iter()
                .filter_map(|runtime| match runtime {
                    ModelRuntime::Rho => Some(crate::config::RHO_RUNTIME_KEY),
                    ModelRuntime::ClaudeCli => Some(crate::config::CLAUDE_CLI_RUNTIME_KEY),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join(", ");
            Err(format!("runtime must be one of {expected}"))
        }
    }
}

fn write_model(model: &ModelSetting, doc: &mut ConfigDocument, key: &str) {
    match model {
        ModelSetting::Rho {
            provider,
            model,
            auth,
        } => {
            doc.remove(&format!("{key}.runtime"));
            doc.set_value(&format!("{key}.provider"), Value::from(provider.as_str()));
            doc.set_value(&format!("{key}.model"), Value::from(model.as_str()));
            match auth {
                Some(auth) => doc.set_value(&format!("{key}.auth"), Value::from(auth.as_str())),
                None => doc.remove(&format!("{key}.auth")),
            }
        }
        ModelSetting::ClaudeCli { model } => {
            doc.set_value(
                &format!("{key}.runtime"),
                Value::from(crate::config::CLAUDE_CLI_RUNTIME_KEY),
            );
            doc.remove(&format!("{key}.provider"));
            doc.remove(&format!("{key}.auth"));
            match model {
                Some(model) => doc.set_value(&format!("{key}.model"), Value::from(model.as_str())),
                None => doc.remove(&format!("{key}.model")),
            }
        }
    }
}

impl ModelSetting {
    /// The model as the protocol carries it, without its auth.
    pub(crate) fn selection(&self) -> rho_protocol::ModelSelection {
        match self {
            Self::Rho {
                provider, model, ..
            } => rho_protocol::ModelSelection::Rho {
                provider: provider.clone(),
                model: model.clone(),
            },
            Self::ClaudeCli { model } => rho_protocol::ModelSelection::ClaudeCli {
                model: model.clone(),
            },
        }
    }

    /// The protocol's `selection`. A Rho model keeps `current`'s auth while
    /// its provider stays, else names none: the protocol picks no auth, so
    /// the loader fills one in, which a session settles on the provider's
    /// auth with credentials.
    pub(crate) fn from_selection(
        selection: &rho_protocol::ModelSelection,
        current: Option<&ModelSetting>,
    ) -> Self {
        match selection {
            rho_protocol::ModelSelection::Rho { provider, model } => {
                let auth = match current {
                    Some(Self::Rho {
                        provider: current,
                        auth,
                        ..
                    }) if current == provider => auth.clone(),
                    _ => None,
                };
                Self::Rho {
                    provider: provider.clone(),
                    model: model.clone(),
                    auth,
                }
            }
            rho_protocol::ModelSelection::ClaudeCli { model } => Self::ClaudeCli {
                model: model.clone(),
            },
        }
    }
}

fn model_wire(model: &ModelSetting) -> SettingValue {
    SettingValue::Model(model.selection())
}

/// The protocol `value` as a model `spec` allows, as
/// [`ModelSetting::from_selection`] reads it.
fn model_from_wire(
    value: &SettingValue,
    spec: &ModelSpec,
    current: Option<&ModelSetting>,
) -> Result<ModelSetting, String> {
    let SettingValue::Model(selection) = value else {
        return takes("a model");
    };
    let runtime = match selection {
        rho_protocol::ModelSelection::Rho { .. } => ModelRuntime::Rho,
        rho_protocol::ModelSelection::ClaudeCli { .. } => ModelRuntime::ClaudeCli,
    };
    if !spec.runtimes.contains(&runtime) {
        return Err("does not run on that runtime".into());
    }
    Ok(ModelSetting::from_selection(selection, current))
}

/// Removes a model's leaves, leaving the other settings of its table,
/// such as its reasoning.
fn remove_model(doc: &mut ConfigDocument, key: &str) {
    for leaf in MODEL_LEAVES {
        doc.remove(&format!("{key}.{leaf}"));
    }
}

fn owns_model_leaf(key: &str, path: &[String]) -> bool {
    let depth = key.split('.').count();
    path_starts_with(path, key)
        && (path.len() == depth
            || (path.len() == depth + 1 && MODEL_LEAVES.contains(&path[depth].as_str())))
}

impl SettingType for ModelSetting {
    type Spec = ModelSpec;
    fn kind(spec: &ModelSpec) -> SettingKind {
        SettingKind::Model {
            runtimes: spec.runtimes.to_vec(),
        }
    }
    fn read(doc: &ConfigDocument, key: &str, spec: &ModelSpec) -> Result<Option<Self>, String> {
        read_model(doc, key, spec)
    }
    fn write(&self, doc: &mut ConfigDocument, key: &str) {
        write_model(self, doc, key);
    }
    fn remove(doc: &mut ConfigDocument, key: &str) {
        remove_model(doc, key);
    }
    fn owns(key: &str, path: &[String]) -> bool {
        owns_model_leaf(key, path)
    }
    fn to_wire(&self) -> Option<SettingValue> {
        Some(model_wire(self))
    }
    fn from_wire(value: &SettingValue, spec: &ModelSpec, current: &Self) -> Result<Self, String> {
        model_from_wire(value, spec, Some(current))
    }
}

/// The conversation model, unset until someone chooses one. A table that
/// names only one of `provider` and `model` reads unset, as no table does,
/// unless its model is an `@alias` whose target names the provider, or
/// that the file does not define, which fails to load. Its
/// table holds other settings, such as the reasoning level and the
/// aliases, so unsetting it removes only the model's own leaves.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ConversationModelSetting(pub(crate) Option<ModelSetting>);

impl SettingType for ConversationModelSetting {
    type Spec = ModelSpec;
    fn kind(spec: &ModelSpec) -> SettingKind {
        ModelSetting::kind(spec)
    }
    fn read(doc: &ConfigDocument, key: &str, spec: &ModelSpec) -> Result<Option<Self>, String> {
        // As config load resolves it, so a table it leaves unset reads
        // unset. An alias the file does not define, or defines badly, is
        // kept for the load to refuse.
        let alias_names_provider = |model: &str| {
            let Some(name) = model.strip_prefix('@') else {
                return false;
            };
            let Ok(Some(target)) = read_string(doc, &format!("{key}.aliases.{name}")) else {
                return true;
            };
            ModelAliases::from_entries(BTreeMap::from([(name.to_owned(), target)]))
                .map_or(true, |aliases| {
                    aliases.get(name).is_some_and(|t| t.provider.is_some())
                })
        };
        Ok(read_model(doc, key, spec)?
            .filter(|model| match model {
                ModelSetting::Rho {
                    provider, model, ..
                } => !model.is_empty() && (!provider.is_empty() || alias_names_provider(model)),
                ModelSetting::ClaudeCli { .. } => true,
            })
            .map(|model| Self(Some(model))))
    }
    fn write(&self, doc: &mut ConfigDocument, key: &str) {
        match &self.0 {
            Some(model) => write_model(model, doc, key),
            None => remove_model(doc, key),
        }
    }
    fn remove(doc: &mut ConfigDocument, key: &str) {
        remove_model(doc, key);
    }
    fn owns(key: &str, path: &[String]) -> bool {
        owns_model_leaf(key, path)
    }
    fn to_wire(&self) -> Option<SettingValue> {
        self.0.as_ref().map(model_wire)
    }
    fn from_wire(value: &SettingValue, spec: &ModelSpec, current: &Self) -> Result<Self, String> {
        model_from_wire(value, spec, current.0.as_ref()).map(|model| Self(Some(model)))
    }
}

/// An internal agent's model, unset until chosen. Unset, the agent has no
/// entry: its other keys, such as `kind`, only qualify a chosen model, and
/// any of them left behind would make an entry again.
impl SettingType for Option<ModelSetting> {
    type Spec = ModelSpec;
    fn kind(spec: &ModelSpec) -> SettingKind {
        ModelSetting::kind(spec)
    }
    fn read(doc: &ConfigDocument, key: &str, spec: &ModelSpec) -> Result<Option<Self>, String> {
        Ok(read_model(doc, key, spec)?.map(Some))
    }
    fn write(&self, doc: &mut ConfigDocument, key: &str) {
        match self {
            Some(model) => write_model(model, doc, key),
            None => doc.remove(key),
        }
    }
    fn remove(doc: &mut ConfigDocument, key: &str) {
        doc.remove(key);
    }
    fn owns(key: &str, path: &[String]) -> bool {
        owns_model_leaf(key, path)
    }
    fn to_wire(&self) -> Option<SettingValue> {
        self.as_ref().map(model_wire)
    }
    fn from_wire(value: &SettingValue, spec: &ModelSpec, current: &Self) -> Result<Self, String> {
        model_from_wire(value, spec, current.as_ref()).map(Some)
    }
}
