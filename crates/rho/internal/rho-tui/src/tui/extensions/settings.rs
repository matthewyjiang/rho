//! The daemon owns the schema, overrides and their revision. Rebuild the whole
//! picker stack from its reply so Esc never returns to an old revision.

use rho_protocol::{
    ExtensionEntry, ExtensionSetting, ExtensionSettingValue as Value, ExtensionSettings,
    ExtensionsSetSettingParams,
};

use super::{
    pages::{self, Selected},
    Page, Request,
};
use crate::tui::{
    picker::{DetailBlock, DetailField, DetailSheet, DetailTone},
    text_input::TextInput,
    App, PickerItem, UiPicker,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::tui) struct Edit {
    pub(super) params: ExtensionsSetSettingParams,
    list_filter: String,
    settings_filter: String,
}

impl Edit {
    pub(super) fn restore(self, entries: Vec<ExtensionEntry>) -> UiPicker {
        let params = self.params;
        let entry = entries
            .iter()
            .find(|e| e.id == params.id && e.settings.is_some())
            .cloned();
        let mut list = pages::list(params.workspace.clone(), entries);
        App::restore_picker_position(&mut list, &params.id, self.list_filter.clone());
        let Some(entry) = entry else { return list };
        let selected = Selected {
            workspace: params.workspace,
            entry: entry.into(),
            filter: self.list_filter,
        };
        let mut manage = selected.clone().manage().with_parent(list);
        App::restore_picker_position(&mut manage, pages::SETTINGS, String::new());
        let mut settings = selected.settings().with_parent(manage);
        App::restore_picker_position(
            &mut settings,
            &format!("edit:{}", params.key),
            self.settings_filter,
        );
        settings
    }
}

fn display(value: &Value) -> String {
    match value {
        Value::Bool(on) => on.to_string(),
        Value::Int(n) => n.to_string(),
        Value::String(text) => format!("{text:?}"),
    }
}

fn detail(settings: &ExtensionSettings, field: Option<&ExtensionSetting>) -> DetailSheet {
    let mut blocks = Vec::new();
    let mut fields = Vec::new();
    if let Some(error) = &settings.error {
        blocks.push(DetailBlock::Error(error.escape_debug().to_string()));
    }
    if let Some(field) = field {
        blocks.push(DetailBlock::Title {
            text: field.name.escape_debug().to_string(),
            tag: None,
        });
        blocks.push(DetailBlock::Paragraph(
            field.description.escape_debug().to_string(),
        ));
        if let Some(error) = &field.error {
            blocks.push(DetailBlock::Error(error.escape_debug().to_string()));
        } else {
            fields.push(DetailField::new(
                "Current",
                display(field.value.as_ref().unwrap_or(&field.default)),
                DetailTone::Normal,
            ));
        }
        fields.push(DetailField::new(
            "Default",
            display(&field.default),
            DetailTone::Normal,
        ));
    }
    fields.push(DetailField::new(
        "File",
        settings.path.to_string_lossy().escape_debug().to_string(),
        DetailTone::Normal,
    ));
    blocks.push(DetailBlock::Fields(fields));
    if field.is_none() && !settings.unused.is_empty() {
        let keys = settings
            .unused
            .iter()
            .map(|key| format!("{key:?}"))
            .collect::<Vec<_>>()
            .join(", ");
        blocks.push(DetailBlock::Muted(format!(
            "Unused settings (kept): {keys}"
        )));
    }
    DetailSheet { blocks }
}

impl Selected {
    pub(super) fn settings(self) -> UiPicker {
        let settings = self
            .entry
            .settings
            .as_ref()
            .expect("Settings opens only for entries with settings");
        let mut items = Vec::new();
        if settings.error.is_none() {
            let mut resets = Vec::new();
            for field in &settings.fields {
                let label = field.name.escape_debug().to_string();
                let verb = match &field.default {
                    _ if field.error.is_some() => "reset",
                    Value::Bool(_) => "toggle",
                    Value::String(_) if !field.choices.is_empty() => "choose",
                    Value::Int(_) | Value::String(_) => "edit",
                };
                let detail = detail(settings, Some(field));
                if field.value.is_some() || field.error.is_some() {
                    resets.push(PickerItem {
                        selection_verb: Some("reset"),
                        detail: Some(detail.clone().into()),
                        ..PickerItem::new(format!("Reset {label}"), format!("reset:{}", field.name))
                    });
                }
                items.push(PickerItem {
                    selection_verb: Some(verb),
                    detail: Some(detail.into()),
                    ..PickerItem::new(label, format!("edit:{}", field.name))
                });
            }
            items.extend(resets);
        }
        // Keep the unused names in one place, not a copy per declared field.
        if items.is_empty() || !settings.unused.is_empty() {
            let label = if settings.unused.is_empty() {
                "Settings file"
            } else {
                "Unused settings (kept)"
            };
            items.push(PickerItem {
                selection_verb: Some("back"),
                detail: Some(detail(settings, /*field*/ None).into()),
                ..PickerItem::new(label.into(), "back".into())
            });
        }
        pages::overlay(
            "settings",
            format!("Settings · {}", self.entry.display_name.escape_debug()),
            items,
            Page::Settings(self),
        )
    }
}

impl App {
    pub(super) fn edit_extension_setting(
        &mut self,
        selected: Selected,
        row: &str,
        settings_filter: String,
    ) {
        let Some(settings) = &selected.entry.settings else {
            return;
        };
        let Some((action, key)) = row.split_once(':') else {
            self.pop_picker_level();
            return;
        };
        let Some(field) = settings.fields.iter().find(|f| f.name == key) else {
            return;
        };
        let mut edit = Box::new(Edit {
            params: ExtensionsSetSettingParams::new(
                selected.workspace,
                selected.entry.id.clone(),
                settings.revision.clone(),
                field.name.clone(),
                /*value*/ None,
            ),
            list_filter: selected.filter,
            settings_filter,
        });
        if action == "reset" || field.error.is_some() {
            self.request_extensions(Request::Setting(edit));
            return;
        }
        let label = key.escape_debug().to_string();
        let value = field.value.as_ref().unwrap_or(&field.default);
        let text = match value {
            Value::Bool(on) => {
                edit.params.value = Some(Value::Bool(!on));
                self.request_extensions(Request::Setting(edit));
                return;
            }
            Value::String(text) if !field.choices.is_empty() => {
                let items = field
                    .choices
                    .iter()
                    .map(|choice| PickerItem::new(format!("{choice:?}"), choice.clone()))
                    .collect();
                let mut picker = UiPicker::extensions(label, items, Page::Choices(edit))
                    .with_confirm_verb("save");
                Self::restore_picker_position(&mut picker, text, String::new());
                self.open_child_picker(picker);
                return;
            }
            Value::Int(n) => n.to_string(),
            // Never seed a single-line editor with terminal controls. Keep
            // ordinary text unquoted; use JSON only for escaped values.
            Value::String(text) if text.contains(char::is_control) => {
                serde_json::to_string(text).expect("strings serialize")
            }
            Value::String(text) => text.clone(),
        };
        edit.params.value = Some(value.clone());
        self.open_input_over_page(TextInput::extension(edit, label, text));
    }

    pub(in crate::tui) fn commit_extension_input(&mut self, mut edit: Box<Edit>, text: String) {
        let value = match &edit.params.value {
            Some(Value::Int(_)) => text
                .parse()
                .map(Value::Int)
                .map_err(|_| "enter a whole number"),
            Some(Value::String(previous)) if previous.contains(char::is_control) => {
                serde_json::from_str(&text)
                    .map(Value::String)
                    .map_err(|_| "enter a quoted JSON string")
            }
            Some(Value::String(_)) => Ok(Value::String(text)),
            Some(Value::Bool(_)) | None => {
                unreachable!("only integers and strings open the editor")
            }
        };
        match value {
            Ok(value) => {
                edit.params.value = Some(value);
                self.request_extensions(Request::Setting(edit));
            }
            Err(error) => self.insert_entry(&Request::Setting(edit).failure(error)),
        }
    }
}
