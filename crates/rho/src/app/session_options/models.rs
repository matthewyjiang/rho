//! The models a session may switch to, and resolving a host's pick into
//! the selection [`crate::app::session_runtime::SessionRuntime::switch_model`]
//! applies.

use std::collections::HashMap;

use rho_protocol as wire;
use rho_providers::{
    model::{
        catalog::{
            self, ModelCatalogEntry, ModelSelection, ModelSelectionError, SelectionAuthContext,
        },
        display_name::model_display_name,
        favorites,
        provider_models::listed_model_id,
    },
    provider::{model_reference, provider_descriptor},
};

use super::reasoning::model_reasoning_levels;
use crate::{
    app::session_runtime::CurrentModel,
    config::{AuthOrigin, Config},
};

/// `current` and the models a session on it may switch to: every model in
/// `available`, plus `current` when no catalog lists it so it stays
/// selectable, favorites first in the TUI picker's order. A draft on a
/// machine with no model set up has no `current`, which the protocol sends
/// as an empty model and auth.
///
/// A current alias (`mistral-medium-latest`) takes the place of the row its
/// model is listed under, keeping that row's label but listing the alias's
/// own reasoning levels, so `current` is always one of the choices, never
/// shows twice, and lists the levels a session on it offers.
///
/// Host pickers are narrow and truncate long labels, so each label is the
/// short name a person recognizes (see [`model_labels`]).
pub(super) fn model_options(
    current: Option<&CurrentModel>,
    favorite_models: &[String],
    mut available: Vec<ModelCatalogEntry>,
) -> wire::ModelOptions {
    let Some(current) = current else {
        return wire::ModelOptions {
            current: wire::ModelRef {
                provider: String::new(),
                model: String::new(),
            },
            auth: String::new(),
            available: model_choices(favorite_models, available),
        };
    };
    let identity = ModelIds::new(&current.provider, &current.model);
    if !available
        .iter()
        .any(|entry| identity.is(&entry.provider, &entry.model))
    {
        available.push(ModelCatalogEntry {
            provider: current.provider.clone(),
            model: current.model.clone(),
            display_name: current.model.clone(),
            auth_modes: vec![current.auth.clone()],
        });
    }
    let mut choices = model_choices(favorite_models, available);
    for choice in choices
        .iter_mut()
        .filter(|choice| identity.is(&choice.model.provider, &choice.model.model))
    {
        if choice.model.model != current.model {
            choice.model.model.clone_from(&current.model);
            choice.reasoning = Some(model_reasoning_levels(&current.provider, &current.model));
        }
    }
    wire::ModelOptions {
        current: wire::ModelRef {
            provider: current.provider.clone(),
            model: current.model.clone(),
        },
        auth: current.auth.clone(),
        available: choices,
    }
}

/// The models of `available` as a picker offers them: `favorite_models`
/// first, each with its short label (see [`model_labels`]) and the
/// reasoning levels a session on it may pick. A session's options and the
/// daemon's model list (`rho/model/list`) both build their choices here, so
/// the two read alike.
pub(crate) fn model_choices(
    favorite_models: &[String],
    available: Vec<ModelCatalogEntry>,
) -> Vec<wire::ModelChoice> {
    let favorites = favorites::normalized_favorite_models(favorite_models);
    let ordered = favorites::reorder_models_by_favorites(available, &favorites);
    model_labels(&ordered)
        .into_iter()
        .zip(ordered)
        .map(|(label, entry)| wire::ModelChoice {
            reasoning: Some(model_reasoning_levels(&entry.provider, &entry.model)),
            model: wire::ModelRef {
                provider: entry.provider,
                model: entry.model,
            },
            label,
        })
        .collect()
}

/// A model that answers to its own id and the id it is listed under, so
/// a current alias (`mistral-small-latest`) matches its listed row
/// (`mistral-small-2603`) as well as a row carrying the alias itself.
pub(crate) struct ModelIds<'a> {
    provider: &'a str,
    model: &'a str,
    listed: String,
}

impl<'a> ModelIds<'a> {
    pub(crate) fn new(provider: &'a str, model: &'a str) -> Self {
        Self {
            provider,
            model,
            listed: listed_model_id(provider, model),
        }
    }

    /// Whether `provider`'s `model` names this model.
    pub(crate) fn is(&self, provider: &str, model: &str) -> bool {
        provider == self.provider && (model == self.model || model == self.listed)
    }
}

/// Finds the choice in a session's [`wire::ModelOptions`], or in a list
/// no session runs on yet (`rho/model/list`), that a host's request names.
/// A session's current model's row also answers to the id a current alias
/// is listed under, since [`model_options`] puts the alias in that row's
/// place: `mistral/mistral-small-2603` names a session's
/// `mistral-small-latest` rather than a model it no longer offers.
pub(crate) struct OfferedModels<'a> {
    available: &'a [wire::ModelChoice],
    /// The session's current model and the ids it answers to.
    current: Option<(&'a wire::ModelRef, ModelIds<'a>)>,
}

impl<'a> OfferedModels<'a> {
    pub(crate) fn new(options: &'a wire::ModelOptions) -> Self {
        Self {
            available: &options.available,
            current: Some((
                &options.current,
                ModelIds::new(&options.current.provider, &options.current.model),
            )),
        }
    }

    /// `available`, which no session runs on, so no row is current.
    pub(crate) fn listed(available: &'a [wire::ModelChoice]) -> Self {
        Self {
            available,
            current: None,
        }
    }

    /// Every choice, in order.
    pub(crate) fn available(&self) -> &'a [wire::ModelChoice] {
        self.available
    }

    /// The choice `reference` (`provider/model`) names, split on its first
    /// `/` so a model id may itself contain slashes.
    pub(crate) fn by_reference(&self, reference: &str) -> Option<&'a wire::ModelChoice> {
        let (provider, model) = reference.split_once('/')?;
        self.available
            .iter()
            .find(|choice| choice.model.provider == provider && self.answers(choice, model))
    }

    /// Whether `choice` answers to the bare model id `model`.
    pub(crate) fn answers(&self, choice: &wire::ModelChoice, model: &str) -> bool {
        choice.model.model == model
            || self.current.as_ref().is_some_and(|(current, ids)| {
                choice.model == **current && ids.is(&choice.model.provider, model)
            })
    }
}

/// Short picker labels, one per entry in order.
///
/// A label is the catalog name (`Claude Opus 5.5`), or the bare model id when no
/// catalog names the model. A label shared by several entries gets its provider
/// appended (`GPT-5.5 (openai-codex)`). When one provider gives several models
/// the same name, those rows show their model ids instead (`gpt-5.6-sol`,
/// `gpt-5.6-sol-pro`), which are unique per provider, with the provider
/// appended only when other providers share the name too.
fn model_labels(entries: &[ModelCatalogEntry]) -> Vec<String> {
    let names = entries
        .iter()
        .map(|entry| {
            model_display_name(&entry.provider, &entry.model).unwrap_or_else(|| entry.model.clone())
        })
        .collect::<Vec<_>>();
    let mut name_counts = HashMap::<&str, usize>::new();
    let mut provider_counts = HashMap::<(&str, &str), usize>::new();
    for (name, entry) in names.iter().zip(entries) {
        *name_counts.entry(name).or_default() += 1;
        *provider_counts.entry((name, &entry.provider)).or_default() += 1;
    }
    names
        .iter()
        .zip(entries)
        .map(|(name, entry)| {
            let shared = name_counts[name.as_str()];
            let within_provider = provider_counts[&(name.as_str(), entry.provider.as_str())];
            match (shared, within_provider) {
                (1, _) => name.clone(),
                (_, 1) => format!("{name} ({})", entry.provider),
                _ if shared == within_provider => entry.model.clone(),
                _ => format!("{} ({})", entry.model, entry.provider),
            }
        })
        .collect()
}

/// A model pick the session cannot switch to: an unknown provider or
/// model, or one no auth the session can use serves. The message is
/// user-facing and names the pick.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub(crate) struct ModelRefused(String);

/// The auth a model pick runs on.
#[derive(Clone, Copy, Debug)]
pub(crate) enum AuthPick<'a> {
    /// This profile, as `--auth` names one, which the model must take.
    /// Whether it has credentials is the switch's to find out.
    Named(&'a str),
    /// The session's own when the model takes it, else one of these, the
    /// profiles that have credentials.
    AnyOf(&'a [String]),
}

impl<'a> AuthPick<'a> {
    /// Whether someone chose the auth this picks.
    pub(crate) fn origin(self) -> AuthOrigin {
        match self {
            Self::Named(_) => AuthOrigin::Configured,
            Self::AnyOf(_) => AuthOrigin::Inferred,
        }
    }

    /// The pick for a switch from `current` to a model of `provider` that
    /// names `asked`, if it names an auth: else, on another provider than
    /// the session's, the one `config` names for it, when it is one of
    /// `available`.
    pub(crate) fn for_switch(
        asked: Option<&'a str>,
        provider: &str,
        current: Option<&CurrentModel>,
        config: &'a Config,
        available: &'a [String],
    ) -> Self {
        let named = || {
            config
                .named_auth(provider)
                .filter(|_| current.is_none_or(|current| current.provider != provider))
                .filter(|named| available.iter().any(|auth| auth == named))
        };
        asked
            .or_else(named)
            .map_or(Self::AnyOf(available), Self::Named)
    }
}

/// The selection for `provider`'s `model` on `auth`: the session's current
/// model as it is, so an advertised current value always resolves even
/// off-catalog, else the catalog's.
pub(crate) fn resolve_model(
    provider: &str,
    model: &str,
    current: Option<&CurrentModel>,
    auth: AuthPick<'_>,
) -> Result<ModelSelection, ModelRefused> {
    let asked = model_reference(provider, model);
    let kept_current =
        current.filter(|current| asked == model_reference(&current.provider, &current.model));
    let kept = |current: &CurrentModel, auth: &str| ModelSelection {
        provider: current.provider.clone(),
        model: current.model.clone(),
        auth: auth.to_owned(),
        from_catalog: false,
    };
    let listed = |context| {
        catalog::resolve_model_selection_for_provider(provider, model, context)
            .map_err(|error| ModelRefused(refusal(error, &asked)))
    };
    let selection = match (auth, kept_current) {
        (AuthPick::AnyOf(_), Some(current)) => kept(current, &current.auth),
        (AuthPick::AnyOf(available), None) => listed(SelectionAuthContext {
            current: current.map(|current| current.auth.as_str()),
            available,
        })?,
        // No catalog entry says which auths an off-catalog model takes;
        // its provider's do.
        (AuthPick::Named(named), Some(current)) => {
            let takes = provider_descriptor(&current.provider)
                .is_some_and(|descriptor| descriptor.auth_mode(named).is_some());
            if takes {
                kept(current, named)
            } else {
                return Err(not_on_auth(&asked, named));
            }
        }
        (AuthPick::Named(named), None) => {
            let available = [named.to_owned()];
            // The catalog picks another auth when the model does not take
            // this one.
            let selection = listed(SelectionAuthContext {
                current: Some(named),
                available: &available,
            })?;
            if selection.auth != named {
                return Err(not_on_auth(&asked, named));
            }
            selection
        }
    };
    Ok(selection)
}

fn not_on_auth(asked: &str, auth: &str) -> ModelRefused {
    ModelRefused(format!("model '{asked}' does not run on auth '{auth}'"))
}

fn refusal(error: ModelSelectionError, asked: &str) -> String {
    match error {
        ModelSelectionError::UnknownProvider { provider } => {
            format!("unknown provider '{provider}' for model value '{asked}'")
        }
        ModelSelectionError::AmbiguousModel { model } => {
            format!("model '{model}' is ambiguous for value '{asked}'")
        }
        ModelSelectionError::Empty => format!("model value '{asked}' is empty"),
        ModelSelectionError::DecisionOnly { provider } => {
            format!("provider '{provider}' serves decision models, not chat (value '{asked}')")
        }
        ModelSelectionError::UnavailableModel {
            provider,
            model,
            hint,
        } => format!(
            "model '{model}' is not available for provider '{provider}' (value '{asked}'). {hint}"
        ),
        // Non-exhaustive: a future variant still reports its own message.
        other => format!("{other} (value '{asked}')"),
    }
}

#[cfg(test)]
#[path = "models_tests.rs"]
mod tests;
