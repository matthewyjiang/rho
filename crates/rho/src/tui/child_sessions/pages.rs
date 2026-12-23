use rho_protocol::{
    AgentRuntime, DaemonFeature, PermissionMode, ReasoningLevel, StartedSessionDefaults,
};

use super::{
    catalog::{runtime_label, Catalog},
    Edit, Field,
};
use crate::{
    permission::PermissionMode as Mode,
    tui::{
        config_row::ConfigRow, picker::OverlayChrome, App, PickerBadge, PickerBadgePlacement,
        PickerBadgeTone, PickerItem, PickerLayout, UiPicker,
    },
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
        Some(ReasoningLevel::Off) => "Off",
        Some(ReasoningLevel::Minimal) => "Minimal",
        Some(ReasoningLevel::Low) => "Low",
        Some(ReasoningLevel::Medium) => "Medium",
        Some(ReasoningLevel::High) => "High",
        Some(ReasoningLevel::Xhigh) => "Extra high",
        Some(ReasoningLevel::Max) => "Max",
        Some(_) => "Unknown",
    }
}

fn models(catalog: &Catalog<'_>, saved: &StartedSessionDefaults) -> Vec<PickerItem> {
    let current = saved.runtime.filter(|r| *r != AgentRuntime::Rho);
    catalog
        .options()
        .into_iter()
        .map(|option| {
            let runtime = option.runtime;
            let section = (runtime.is_some() || option.model.is_some())
                .then(|| runtime_label(runtime.unwrap_or(AgentRuntime::Rho)).into());
            let selected = current == runtime && saved.model == option.model;
            let edit = Edit::Model {
                runtime,
                model: option.model,
            };
            PickerItem {
                section,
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
        let catalog = Catalog {
            models: settings.map_or(&[], |s| s.models()),
            runtimes: &state.runtimes,
            default_model: state.default_model.as_ref(),
        };
        let active = catalog.active(saved);
        let unreadable = saved.permission_mode == Some(PermissionMode::Unknown);
        let reasoning = !unreadable
            && !active.levels.is_empty()
            && self.supports_children(DaemonFeature::StartedSessionReasoning);
        if let Some(field) = field {
            let items = match field {
                Field::Model if unreadable => return None,
                Field::Model => models(&catalog, saved),
                Field::Reasoning if !reasoning => return None,
                Field::Reasoning => std::iter::once(None)
                    .chain(active.levels.into_iter().map(Some))
                    .map(|level| {
                        choice(
                            level_label(level).into(),
                            Edit::Reasoning(level),
                            level == saved.reasoning,
                        )
                    })
                    .collect(),
                Field::Mode => std::iter::once(None)
                    .chain(Mode::ALL.into_iter().map(|m| Some(m.into())))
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

        let live = self.supports_children(DaemonFeature::StartedSessionsInherit);
        let source = state
            .source
            .as_ref()
            .filter(|s| live && s.session.is_some());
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
                preview: runtime.map(|r| runtime_label(r).into()),
                ..Field::Model.row(active.label)
            });
        }
        if reasoning {
            items.push(Field::Reasoning.row(level_label(saved.reasoning).into()));
        }
        items.push(Field::Mode.row(mode_label(saved.permission_mode).into()));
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
        let note = if unreadable {
            Some("Rho can't read the saved choice. Set the permission mode again.".into())
        } else {
            active
                .unavailable
                .or_else(|| live.then(|| "Applies to new child sessions".into()))
        };
        Some(
            overlay("Child sessions".into(), items)
                .with_badge_placement(PickerBadgePlacement::Column)
                .with_overlay_notes(subtitle, note)
                .with_close_hint(),
        )
    }
}
