//! Offline model selection for editing global model instructions.

use anyhow::{ensure, Context};
use rho_providers::{
    model::{catalog, favorites},
    provider,
};

use super::{picker::standalone, PickerItem, PickerKeyHints, PickerLayout, UiPicker};
use rho_sessions::config::Config;

pub(crate) async fn select(
    config: &Config,
    provider_filter: Option<&str>,
) -> anyhow::Result<Option<catalog::ModelCatalogEntry>> {
    config.providers.activate()?;
    let mut entries = locally_known_models();
    // The conversation model, as `provider` and `model`, when one is set up.
    let current = match &config.conversation_model {
        Some(chosen) => {
            let resolved = config.model_aliases.resolve(&chosen.model)?;
            let provider = resolved.provider.as_deref().unwrap_or(&chosen.provider);
            let provider = provider::legacy_provider_alias(provider)
                .map_or(provider, |(canonical, _)| canonical);
            Some((provider.to_owned(), resolved.model))
        }
        None => None,
    };
    let is_current = |entry: &catalog::ModelCatalogEntry| {
        current
            .as_ref()
            .is_some_and(|(provider, model)| entry.provider == *provider && entry.model == *model)
    };
    // A configured pass-through model may not have a catalog entry yet.
    if let Some((provider, model)) = current.as_ref().filter(|_| !entries.iter().any(is_current)) {
        entries.push(catalog::ModelCatalogEntry {
            provider: provider.clone(),
            model: model.clone(),
            display_name: model.clone(),
            auth_modes: Vec::new(),
        });
    }
    entries.retain(|entry| provider_filter.is_none_or(|filter| entry.provider == filter));
    ensure!(
        !entries.is_empty(),
        "no locally known models for provider '{}'; pass --model <MODEL> to edit directly",
        provider_filter.unwrap_or("all")
    );
    let favorites = favorites::normalized_favorite_models(&config.favorite_models);
    let entries = favorites::reorder_models_by_favorites(entries, &favorites);
    let items = entries
        .iter()
        .map(|entry| {
            let reference = provider::model_reference(&entry.provider, &entry.model);
            PickerItem {
                selection_verb: Some("edit"),
                ..PickerItem::new(reference.clone(), reference)
            }
        })
        .collect();
    let mut picker = UiPicker::models("Select model prompt", items)
        .with_layout(PickerLayout::Overlay)
        .with_confirm_verb("edit")
        .with_key_hints(PickerKeyHints {
            tab: super::TabKey::CompleteFilter,
            ..Default::default()
        });
    picker.selected = entries.iter().position(is_current).unwrap_or(0);
    let settings = super::TuiSettings::load(&rho_other_agents::paths::rho_dir()?)?;
    let Some(selected) = standalone::select(picker, &settings.keybindings, &settings.theme).await?
    else {
        return Ok(None);
    };
    entries
        .into_iter()
        .find(|entry| provider::model_reference(&entry.provider, &entry.model) == selected)
        .map(Some)
        .context("selected model is no longer in the picker")
}

/// Static catalog plus locally cached models, without credential filtering.
///
/// Equivalent to `catalog::locally_known_models`, which is not in published
/// `rho-providers` 2.6.0. Passing every registered auth mode through
/// [`catalog::available_models_for_auths`] is the published equivalent.
fn locally_known_models() -> Vec<catalog::ModelCatalogEntry> {
    let auths = provider::providers()
        .into_iter()
        .flat_map(|descriptor| descriptor.auth_modes().map(|mode| mode.id.to_string()))
        .collect::<Vec<_>>();
    catalog::available_models_for_auths(&auths)
}
