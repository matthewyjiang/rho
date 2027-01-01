//! Rows and confirmation use the same permissions. Labels never identify the target.

use std::{path::PathBuf, sync::Arc};

use super::settings;
use crate::tui::{
    picker::{DetailBlock, DetailField, DetailSheet, DetailTone, OverlayChrome, OverlayShape},
    InlineChoice, InlineChoiceOption, PickerBadge, PickerBadgeTone as Tone, PickerItem,
    PickerLayout, UiPicker,
};
use rho_protocol::{
    ExtensionDefinition, ExtensionEntry, ExtensionOrigin, ExtensionStatus as Status,
};
use uuid::Uuid;

const WARNING: &str =
    "These programs run with your permissions before command approval. They are not sandboxed.";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::tui) enum Page {
    Pending(Uuid),
    List {
        workspace: Option<PathBuf>,
        entries: Arc<[ExtensionEntry]>,
    },
    Manage(Selected),
    Settings(Selected),
    Choices {
        edit: Box<super::Edit>,
        options: Vec<rho_protocol::ExtensionSettingValue>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::tui) struct Selected {
    pub(super) workspace: Option<PathBuf>,
    pub(super) entry: Arc<ExtensionEntry>,
    pub(super) filter: String,
}

pub(super) const SETTINGS: &str = "settings";

impl Selected {
    pub(super) fn manage(self) -> UiPicker {
        let entry = &self.entry;
        let action = Action::for_entry(entry);
        let mut items = Vec::new();
        let label = match action {
            Action::Enable => Some("Turn on"),
            Action::Disable => Some("Turn off"),
            Action::Review => Some("Review"),
            Action::Close => None,
        };
        if let Some(label) = label {
            items.push(PickerItem {
                selection_verb: Some(action.verb()),
                detail: Some(details(entry).into()),
                ..PickerItem::new(label.into(), "approval".into())
            });
        }
        items.push(PickerItem {
            selection_verb: Some("open"),
            badge: settings::invalid_badge(entry),
            detail: Some(details(entry).into()),
            ..PickerItem::new("Settings".into(), SETTINGS.into())
        });
        overlay(
            "actions",
            entry.display_name.escape_debug().to_string(),
            items,
            Page::Manage(self),
        )
    }
}

pub(super) fn overlay(
    nav: &str,
    title: impl Into<String>,
    items: Vec<PickerItem>,
    page: Page,
) -> UiPicker {
    UiPicker::extensions(title, items, page)
        .with_layout(PickerLayout::Overlay)
        .with_overlay_shape(OverlayShape::Viewer)
        .with_overlay_chrome(OverlayChrome {
            nav_label: format!(" {}", nav.to_uppercase()),
            detail_label: None,
            nav_keys_hint: format!("↑↓ {nav}"),
        })
}

pub(super) enum Action {
    Enable,
    Review,
    Disable,
    Close,
}

impl Action {
    pub(super) fn for_entry(entry: &ExtensionEntry) -> Self {
        match entry.status {
            Status::Enabled
            | Status::Invalid {
                has_grant: true, ..
            } => Self::Disable,
            Status::Disabled => Self::Enable,
            Status::Changed
            | Status::CodeChanged
            | Status::PermissionsChanged { .. }
            | Status::NeedsApproval => Self::Review,
            _ => Self::Close,
        }
    }
    fn verb(self) -> &'static str {
        match self {
            Self::Enable => "turn on",
            Self::Disable => "turn off",
            Self::Review => "review",
            Self::Close => "close",
        }
    }
}

pub(super) fn list(workspace: Option<PathBuf>, entries: Vec<ExtensionEntry>) -> UiPicker {
    if entries.is_empty() {
        return UiPicker::dismiss("Extensions", Vec::new()).with_empty_message(
            "No extensions found. Put a .star file in ~/.rho/extensions/ or a project's .rho/extensions/.",
        );
    }
    let items = entries
        .iter()
        .map(|item| PickerItem {
            section: match item.origin {
                ExtensionOrigin::User => Some("User".into()),
                ExtensionOrigin::Project => Some("Project".into()),
                _ => None,
            },
            selection_verb: Some(if settings::has_page(item) {
                "open"
            } else {
                Action::for_entry(item).verb()
            }),
            badge: Some(settings::invalid_badge(item).unwrap_or_else(|| badge(&item.status))),
            detail: Some(details(item).into()),
            ..PickerItem::new(
                item.display_name.escape_debug().to_string(),
                item.id.clone(),
            )
        })
        .collect();
    overlay(
        "extensions",
        "Extensions",
        items,
        Page::List {
            workspace,
            entries: entries.into(),
        },
    )
}

fn badge(status: &Status) -> PickerBadge {
    let (text, tone) = match status {
        Status::Disabled => ("off", Tone::Muted),
        Status::Enabled => ("on", Tone::Healthy),
        Status::Changed | Status::CodeChanged | Status::PermissionsChanged { .. } => {
            ("changed", Tone::Warning)
        }
        Status::NeedsApproval => ("needs approval", Tone::Warning),
        Status::Invalid { .. } => ("invalid", Tone::Error),
        _ => ("Not yet supported", Tone::Muted),
    };
    PickerBadge {
        text: text.into(),
        tone,
    }
}

fn permissions(values: &[String]) -> String {
    if values.is_empty() {
        return "nothing".into();
    }
    values
        .iter()
        .map(|value| {
            if value == "nothing" || value.contains([',', '(', ')']) || value.trim() != value {
                format!("{value:?}")
            } else {
                value.escape_debug().to_string()
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

struct Permission {
    label: &'static str,
    value: String,
    previous: Option<String>,
}

fn review(status: &Status, definition: &ExtensionDefinition) -> [Permission; 2] {
    let (runs, writes) = match status {
        Status::PermissionsChanged { runs, writes } => {
            (Some(runs.as_slice()), Some(writes.as_slice()))
        }
        _ => (None, None),
    };
    let row = |label, values: &[String], previous: Option<&[String]>| Permission {
        label,
        value: permissions(values),
        previous: previous
            .filter(|old| *old != values)
            .map(|old| format!("(was: {})", permissions(old))),
    };
    [
        row("Can run", &definition.runs, runs),
        row("Can write to", &definition.writes, writes),
    ]
}

pub(super) fn confirmation(
    name: &str,
    status: &Status,
    definition: &ExtensionDefinition,
) -> anyhow::Result<InlineChoice> {
    let mut lines = Vec::new();
    for row in review(status, definition) {
        let mut line = format!("{}: {}", row.label, row.value);
        if let Some(note) = row.previous {
            line.push(' ');
            line.push_str(&note);
        }
        lines.push(line);
    }
    match status {
        Status::CodeChanged => lines.push("Permissions unchanged".into()),
        Status::Changed => lines.push("Earlier permissions unknown".into()),
        _ => {}
    }
    if !definition.runs.is_empty() {
        lines.push(WARNING.into());
    }
    let (title, options) = if matches!(status, Status::Disabled) {
        (
            format!("Turn on {name}?"),
            vec![
                InlineChoiceOption::available("no", 'n', "No", ""),
                InlineChoiceOption::available("yes", 'y', "Yes", ""),
            ],
        )
    } else {
        (
            if matches!(status, Status::NeedsApproval) {
                format!("Turn on {name}?")
            } else {
                format!("Turn on the new version of {name}?")
            },
            vec![
                InlineChoiceOption::without_shortcut("disable", "Turn off"),
                InlineChoiceOption::without_shortcut("yes", "Turn on the new version"),
            ],
        )
    };
    InlineChoice::new(title, lines.join("\n"), options)
}

fn details(entry: &ExtensionEntry) -> DetailSheet {
    let mut blocks = vec![DetailBlock::Title {
        text: entry.display_name.escape_debug().to_string(),
        tag: Some(badge(&entry.status)),
    }];
    if let Status::Invalid { error, .. } = &entry.status {
        blocks.push(DetailBlock::Error(error.escape_debug().to_string()));
    }
    if let Some(settings) = &entry.settings {
        if let Some(error) = &settings.error {
            if settings.fields.is_empty() {
                blocks.push(DetailBlock::Muted(format!(
                    "{}: {}",
                    settings.path.to_string_lossy().escape_debug(),
                    settings::plain(error)
                )));
            } else {
                blocks.push(DetailBlock::Error(settings::plain(error)));
            }
        }
        for field in &settings.fields {
            if let Some(error) = &field.error {
                blocks.push(DetailBlock::Error(format!(
                    "{} {}",
                    field.name.escape_debug(),
                    settings::plain(error)
                )));
            }
        }
    }
    if let Some(definition) = &entry.definition {
        if !definition.description.is_empty() {
            blocks.push(DetailBlock::Paragraph(
                definition.description.escape_debug().to_string(),
            ));
        }
        blocks.push(DetailBlock::Fields(
            review(&entry.status, definition)
                .into_iter()
                .map(|row| {
                    let field = DetailField::new(row.label, row.value, DetailTone::Normal);
                    match row.previous {
                        Some(note) => field.with_note(note),
                        None => field,
                    }
                })
                .collect(),
        ));
        if !definition.runs.is_empty() {
            blocks.push(DetailBlock::Warning(WARNING.into()));
        }
    }
    blocks.push(DetailBlock::Rule);
    let mut fields = Vec::new();
    if let Some(path) = &entry.path {
        fields.push(DetailField::new(
            "Location",
            path.to_string_lossy().escape_debug().to_string(),
            DetailTone::Normal,
        ));
    }
    if let Some(definition) = &entry.definition {
        fields.push(DetailField::new(
            "Version",
            definition.version.escape_debug().to_string(),
            DetailTone::Normal,
        ));
    }
    blocks.push(DetailBlock::Fields(fields));
    if !entry.pending.is_empty() {
        blocks.push(DetailBlock::Muted(format!(
            "Not yet supported: {}",
            entry.pending.join(", ")
        )));
    }
    if let Some(note) = entry.settings.as_ref().and_then(settings::unused) {
        blocks.push(DetailBlock::Muted(note));
    }
    DetailSheet { blocks }
}
