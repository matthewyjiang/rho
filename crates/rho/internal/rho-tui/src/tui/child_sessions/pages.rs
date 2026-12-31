use rho_protocol::{
    AgentRuntime, DaemonFeature, ModelRef, ModelSelection, PermissionMode, ReasoningLevel,
    SettingKey, SettingValue, StartedSessionDefaults,
};
use rho_providers::reasoning::ReasoningLevel as Level;

use super::{
    catalog::{runtime_label, Catalog, Chosen},
    Edit, Field,
};
use crate::tui::{
    config_row::ConfigRow, daemon_settings::SettingsNamespace, picker::OverlayChrome, App,
    PickerBadge, PickerBadgePlacement, PickerBadgeTone, PickerItem, PickerLayout, UiPicker,
};
use rho_other_agents::permission::PermissionMode as Mode;
use rho_sessions::{
    app::{reasoning_from_wire, reasoning_to_wire},
    config::Choice,
};

impl Field {
    fn label(self) -> &'static str {
        match self {
            Self::Model => "Model",
            Self::Reasoning => "Reasoning",
            Self::Mode => "Permission mode",
        }
    }

    fn row(self, text: String) -> PickerItem {
        PickerItem {
            badge: Some(PickerBadge {
                text,
                tone: PickerBadgeTone::Editable,
            }),
            ..PickerItem::new(
                self.label().into(),
                ConfigRow::ChildPage { field: self }.encode(),
            )
        }
    }
}

fn choice(label: String, edit: Edit, selected: bool) -> PickerItem {
    PickerItem {
        badge: selected.then(|| PickerBadge {
            text: "selected".into(),
            tone: PickerBadgeTone::Selected,
        }),
        ..PickerItem::new(label, ConfigRow::ChildEdit { edit }.encode())
    }
}

fn mode_label(mode: Option<PermissionMode>) -> &'static str {
    match mode {
        None => "Default",
        Some(mode) => Mode::try_from(mode).map_or("Unknown", Mode::label),
    }
}

fn level_label(level: Option<ReasoningLevel>) -> &'static str {
    match level {
        None => "Default",
        Some(level) => reasoning_from_wire(level).map_or("Unknown", Choice::choice_label),
    }
}

fn models(catalog: &Catalog<'_>, saved: &StartedSessionDefaults) -> Vec<PickerItem> {
    let chosen = Chosen::saved(saved);
    catalog
        .options(saved)
        .into_iter()
        .map(|option| {
            let runtime = option.runtime;
            let section = (runtime.is_some() || option.model.is_some())
                .then(|| runtime_label(runtime.unwrap_or(AgentRuntime::Rho)).into_owned());
            let selected = chosen.is(runtime, option.model.as_ref());
            let search_terms = option
                .model
                .iter()
                .map(|m| format!("{}/{}", m.provider, m.model))
                .collect();
            let edit = Edit::Model {
                runtime,
                model: option.model,
            };
            PickerItem {
                section,
                search_terms,
                ..choice(option.label, edit, selected)
            }
        })
        .collect()
}

fn overlay(title: String, items: Vec<PickerItem>) -> UiPicker {
    UiPicker::config(title, items)
        .with_layout(PickerLayout::Overlay)
        .with_overlay_chrome(OverlayChrome {
            nav_keys_hint: "↑↓ items".into(),
            ..Default::default()
        })
}

impl App {
    pub(in crate::tui) fn child_sessions_picker(&self, field: Option<Field>) -> Option<UiPicker> {
        let state = &self.child_sessions;
        let saved = &state.defaults;
        let settings = self.daemon_settings.as_ref();
        let default = settings.and_then(|s| {
            s.value(
                SettingsNamespace::Agent,
                &SettingKey::new(rho_protocol::methods::CONVERSATION_MODEL),
            )
        });
        let default_model = match default {
            Some(SettingValue::Model(ModelSelection::Rho { provider, model })) => self
                .info
                .runtime
                .model_aliases
                .resolve(model)
                .ok()
                .map(|resolved| ModelRef {
                    provider: resolved.provider.unwrap_or_else(|| provider.clone()),
                    model: resolved.model,
                }),
            _ => None,
        };
        let catalog = Catalog {
            models: settings
                .filter(|s| s.unlisted_models().is_none())
                .map(|s| s.models()),
            runtimes: state.runtimes.as_deref(),
            default_model: default_model.as_ref(),
        };
        let active = catalog.active(saved);
        let unreadable = saved.permission_mode == Some(PermissionMode::Unknown);
        let live = self.supports_children(DaemonFeature::StartedSessionsInherit);
        let source = state
            .source
            .as_ref()
            .filter(|s| live && s.session.is_some());
        let repair_at_source = unreadable && source.is_some_and(|s| !s.overridden);
        let reasoning = !unreadable
            && !active.levels.is_empty()
            && self.supports_children(DaemonFeature::StartedSessionReasoning);
        if let Some(field) = field {
            if repair_at_source || state.saving {
                return None;
            }
            let items = match field {
                Field::Model if unreadable => return None,
                Field::Model => models(&catalog, saved),
                Field::Reasoning if !reasoning => return None,
                Field::Reasoning => std::iter::once(None)
                    .chain(
                        Level::ALL
                            .map(reasoning_to_wire)
                            .into_iter()
                            // A saved level shows even when the model lacks it.
                            .filter(|l| saved.reasoning == Some(*l) || active.levels.contains(l))
                            .map(Some),
                    )
                    .map(|level| {
                        choice(
                            level_label(level).into(),
                            Edit::Reasoning(level),
                            level == saved.reasoning,
                        )
                    })
                    .collect(),
                Field::Mode => std::iter::once(None)
                    .chain(
                        Mode::ALL
                            .into_iter()
                            .map(PermissionMode::from)
                            // A saved mode shows even when it can't run.
                            .filter(|m| {
                                saved.permission_mode == Some(*m) || catalog.takes(saved, *m)
                            })
                            .map(Some),
                    )
                    .map(|mode| {
                        choice(
                            mode_label(mode).into(),
                            Edit::Mode(mode),
                            mode == saved.permission_mode,
                        )
                    })
                    .collect(),
            };
            return Some(
                overlay(format!("Child sessions · {}", field.label()), items)
                    .with_confirm_verb("select"),
            );
        }

        let subtitle = source.map(|s| {
            if s.overridden {
                "Overridden".to_owned()
            } else {
                format!(
                    "Inherited from {}",
                    state.source_title.as_deref().unwrap_or("another session")
                )
            }
        });
        let mut items = Vec::new();
        if !unreadable {
            let runtime = saved.runtime.filter(|r| *r != AgentRuntime::Rho);
            items.push(PickerItem {
                preview: runtime.map(|r| runtime_label(r).into_owned()),
                ..Field::Model.row(active.label)
            });
        }
        if reasoning {
            items.push(Field::Reasoning.row(level_label(saved.reasoning).into()));
        }
        if !repair_at_source {
            items.push(Field::Mode.row(mode_label(saved.permission_mode).into()));
        }
        if source.is_some_and(|s| s.overridden) {
            items.push(PickerItem {
                selection_verb: Some("remove"),
                ..PickerItem::new(
                    "Remove override".into(),
                    ConfigRow::ChildEdit {
                        edit: Edit::Inherit,
                    }
                    .encode(),
                )
            });
        }
        let note = if state.saving {
            Some("Saving…".into())
        } else if repair_at_source {
            Some("Set the permission mode again in the session above.".into())
        } else if unreadable {
            Some("Rho can't read the saved choice. Set the permission mode again.".into())
        } else {
            active
                .unavailable
                .or_else(|| {
                    let mode = saved.permission_mode?;
                    let runtime = saved.runtime.unwrap_or(AgentRuntime::Rho);
                    (!catalog.takes(saved, mode)).then(|| {
                        format!(
                            "{} can't run in {} mode now.",
                            runtime_label(runtime),
                            mode_label(Some(mode))
                        )
                    })
                })
                .or_else(|| live.then(|| "Applies to new child sessions".into()))
        };
        Some(
            overlay("Child sessions".into(), items)
                .with_empty_message("Rho can't read the inherited settings.")
                .with_badge_placement(PickerBadgePlacement::Column)
                .with_overlay_notes(subtitle, note)
                .with_close_hint(),
        )
    }
}
