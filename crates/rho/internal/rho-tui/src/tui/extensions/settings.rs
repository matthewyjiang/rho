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
    App, PickerBadge, PickerBadgeTone as Tone, PickerItem, UiPicker,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::tui) struct Edit {
    pub(super) params: ExtensionsSetSettingParams,
    default: Value,
    list_filter: String,
    settings_filter: String,
}

impl Edit {
    pub(super) fn save(mut self: Box<Self>, value: Option<Value>) -> Request {
        self.params.value = value.filter(|value| value != &self.default);
        Request::Setting(self)
    }

    pub(super) fn restore(self, entries: Vec<ExtensionEntry>) -> UiPicker {
        let params = self.params;
        let entry = entries
            .iter()
            .find(|e| e.id == params.id && has_page(e))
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
        App::restore_picker_position(&mut settings, &params.key, self.settings_filter);
        settings
    }
}

pub(super) fn has_page(entry: &ExtensionEntry) -> bool {
    entry
        .settings
        .as_ref()
        .is_some_and(|settings| settings.error.is_some() || !settings.fields.is_empty())
}

fn invalid() -> PickerBadge {
    PickerBadge {
        text: "invalid".into(),
        tone: Tone::Error,
    }
}

pub(super) fn invalid_badge(entry: &ExtensionEntry) -> Option<PickerBadge> {
    let settings = entry.settings.as_ref()?;
    (settings.error.is_some() || settings.fields.iter().any(|field| field.error.is_some()))
        .then(invalid)
}

// Errors already quote the offending value. Escape only terminal controls.
pub(super) fn plain(text: &str) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        if ch.is_control() {
            out.extend(ch.escape_debug());
        } else {
            out.push(ch);
        }
    }
    out
}

fn string_label(text: &str) -> String {
    if text.is_empty()
        || text.trim() != text
        || text.contains([',', '"', '\\'])
        || text.contains(char::is_control)
    {
        format!("{text:?}")
    } else {
        text.into()
    }
}

pub(super) fn unused(settings: &ExtensionSettings) -> Option<String> {
    (!settings.unused.is_empty()).then(|| {
        let keys = settings
            .unused
            .iter()
            .map(|key| string_label(key))
            .collect::<Vec<_>>()
            .join(", ");
        format!("Unused settings (kept): {keys}")
    })
}

fn display(value: &Value) -> String {
    match value {
        Value::Bool(true) => "on".into(),
        Value::Bool(false) => "off".into(),
        Value::Int(n) => n.to_string(),
        Value::String(text) => string_label(text),
        _ => "Not yet supported".into(),
    }
}

fn editable(field: &ExtensionSetting) -> bool {
    let known = |v: &Value| matches!(v, Value::Bool(_) | Value::Int(_) | Value::String(_));
    known(&field.default) && field.value.as_ref().is_none_or(known)
}

fn field_row(field: &ExtensionSetting, file: &DetailField) -> PickerItem {
    let label = field.name.escape_debug().to_string();
    let mut blocks = vec![
        DetailBlock::Title {
            text: label.clone(),
            tag: None,
        },
        DetailBlock::Paragraph(plain(&field.description)),
    ];
    let mut fields = Vec::new();
    let badge = if let Some(error) = &field.error {
        blocks.push(DetailBlock::Error(plain(error)));
        invalid()
    } else {
        let text = display(field.value.as_ref().unwrap_or(&field.default));
        fields.push(DetailField::new(
            "Current",
            text.clone(),
            DetailTone::Normal,
        ));
        PickerBadge {
            text,
            tone: if field.value.is_some() {
                Tone::Normal
            } else {
                Tone::Muted
            },
        }
    };
    fields.push(DetailField::new(
        "Default",
        display(&field.default),
        DetailTone::Normal,
    ));
    fields.push(file.clone());
    blocks.push(DetailBlock::Fields(fields));
    let verb = match &field.default {
        _ if !editable(field) => "back",
        Value::Bool(_) if field.error.is_some() => "choose",
        Value::Bool(_) => "toggle",
        Value::String(_) if !field.choices.is_empty() => "choose",
        Value::Int(_) | Value::String(_) => "edit",
        _ => "back",
    };
    PickerItem {
        selection_verb: Some(verb),
        badge: Some(badge),
        detail: Some(DetailSheet { blocks }.into()),
        ..PickerItem::new(label, field.name.clone())
    }
}

impl Selected {
    pub(super) fn settings(self) -> UiPicker {
        let settings = self
            .entry
            .settings
            .as_ref()
            .expect("Settings opens only for entries with settings");
        let file = DetailField::new(
            "File",
            settings.path.to_string_lossy().escape_debug().to_string(),
            DetailTone::Normal,
        );
        let items = if let Some(error) = &settings.error {
            let blocks = vec![
                DetailBlock::Error(plain(error)),
                DetailBlock::Fields(vec![file]),
            ];
            vec![PickerItem {
                selection_verb: Some("back"),
                detail: Some(DetailSheet { blocks }.into()),
                ..PickerItem::new("Settings file".into(), String::new())
            }]
        } else {
            settings
                .fields
                .iter()
                .map(|field| field_row(field, &file))
                .collect()
        };
        let note = unused(settings);
        pages::overlay(
            "settings",
            format!("Settings · {}", self.entry.display_name.escape_debug()),
            items,
            Page::Settings(self),
        )
        .with_overlay_notes(/*subtitle*/ None, note)
    }
}

fn choices(field: &ExtensionSetting, edit: Box<Edit>) -> UiPicker {
    let mut options = match field.default {
        Value::Bool(_) => vec![Value::Bool(true), Value::Bool(false)],
        Value::String(_) => field.choices.iter().cloned().map(Value::String).collect(),
        _ => unreachable!("only booleans and enumerated strings have choices"),
    };
    let can_reset = field.value.is_some() || field.error.is_some();
    if can_reset {
        options.retain(|value| value != &field.default);
        options.insert(0, field.default.clone());
    }
    let current = field.value.as_ref().unwrap_or(&field.default);
    let selected = options.iter().position(|value| value == current);
    let mut items: Vec<_> = options
        .iter()
        .enumerate()
        .map(|(index, value)| {
            let mut label = display(value);
            if can_reset && value == &field.default {
                label = format!("Default ({label})");
            }
            PickerItem::new(label, index.to_string())
        })
        .collect();
    if let Some(first) = items.first_mut() {
        first.section = Some(plain(&field.description));
    }
    let mut picker = UiPicker::extensions(
        field.name.escape_debug().to_string(),
        items,
        Page::Choices { edit, options },
    )
    .with_confirm_verb("save");
    if let Some(index) = selected {
        picker.selected = index;
    }
    picker
}

impl App {
    pub(super) fn edit_extension_setting(
        &mut self,
        selected: Selected,
        key: &str,
        settings_filter: String,
    ) {
        let Some(settings) = &selected.entry.settings else {
            return;
        };
        if settings.error.is_some() {
            self.pop_picker_level();
            return;
        };
        let Some(field) = settings.fields.iter().find(|f| f.name == key) else {
            return;
        };
        if !editable(field) {
            self.pop_picker_level();
            return;
        }
        let mut edit = Box::new(Edit {
            params: ExtensionsSetSettingParams::new(
                selected.workspace,
                selected.entry.id.clone(),
                settings.revision.clone(),
                field.name.clone(),
                /*value*/ None,
            ),
            default: field.default.clone(),
            list_filter: selected.filter,
            settings_filter,
        });
        let label = key.escape_debug().to_string();
        let value = field.value.as_ref().unwrap_or(&field.default);
        let text = match value {
            Value::Bool(_) if field.error.is_some() => {
                self.open_child_picker(choices(field, edit));
                return;
            }
            Value::Bool(on) => {
                self.request_extensions(edit.save(Some(Value::Bool(!on))));
                return;
            }
            Value::String(_) if !field.choices.is_empty() => {
                self.open_child_picker(choices(field, edit));
                return;
            }
            Value::Int(n) => n.to_string(),
            // Never seed a single-line editor with terminal controls. Keep
            // ordinary text unquoted; use JSON only for escaped values.
            Value::String(text) if text.contains(char::is_control) => {
                serde_json::to_string(text).expect("strings serialize")
            }
            Value::String(text) => text.clone(),
            _ => return,
        };
        edit.params.value = Some(value.clone());
        let description = plain(&field.description);
        let hint = (field.error.is_some() || field.value.is_some())
            .then(|| format!("empty uses default ({})", display(&field.default)));
        self.open_input_over_page(TextInput::extension(edit, label, text, description, hint));
    }

    pub(in crate::tui) fn commit_extension_input(&mut self, edit: Box<Edit>, text: String) {
        if text.is_empty() {
            self.request_extensions(edit.save(/*value*/ None));
            return;
        }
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
            _ => {
                unreachable!("only integers and strings open the editor")
            }
        };
        match value {
            Ok(value) => self.request_extensions(edit.save(Some(value))),
            Err(error) => self.insert_entry(&Request::Setting(edit).failure(error)),
        }
    }
}
