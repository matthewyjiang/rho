//! Rows and confirmation use the same permissions. Labels never identify the target.

use std::{path::PathBuf, sync::Arc};

use super::{install, settings};
use crate::tui::{
    picker::{DetailBlock, DetailField, DetailSheet, DetailTone, OverlayChrome, OverlayShape},
    InlineChoice, InlineChoiceOption, PickerBadge, PickerBadgeTone as Tone, PickerItem,
    PickerLayout, UiPicker,
};
use rho_protocol::{
    ExtensionDefinition, ExtensionEntry, ExtensionOrigin, ExtensionStatus as Status,
    ExtensionsListResponse,
};
use rho_sessions::extensions::permission_list;
use uuid::Uuid;

pub(super) const WARNING: &str =
    "These programs run with your permissions, without asking first. They are not sandboxed.";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::tui) enum Page {
    Pending(Uuid),
    List {
        workspace: Option<PathBuf>,
        project: Option<PathBuf>,
        entries: Arc<[ExtensionEntry]>,
    },
    Scope {
        workspace: Option<PathBuf>,
        source: String,
    },
    Packages(rho_protocol::ExtensionsPrepareParams),
    Review(Box<install::Apply>),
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

pub(super) const ADD: &str = "add";
pub(super) const UPDATE: &str = "update";
pub(super) const REMOVE: &str = "remove";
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
        if settings::has_page(entry) {
            items.push(PickerItem {
                selection_verb: Some("open"),
                badge: settings::invalid_badge(entry),
                detail: Some(details(entry).into()),
                ..PickerItem::new("Settings".into(), SETTINGS.into())
            });
        }
        if entry.install.is_some() {
            items.push(PickerItem {
                selection_verb: Some("check"),
                detail: Some(details(entry).into()),
                ..PickerItem::new("Update".into(), UPDATE.into())
            });
            items.push(PickerItem {
                selection_verb: Some("review"),
                detail: Some(details(entry).into()),
                ..PickerItem::new("Remove".into(), REMOVE.into())
            });
        }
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

fn is_built_in(entry: &ExtensionEntry) -> bool {
    entry.origin == ExtensionOrigin::BuiltIn
}

pub(super) fn has_actions(entry: &ExtensionEntry) -> bool {
    entry.install.is_some() || settings::has_page(entry) || is_built_in(entry)
}

pub(super) fn list(workspace: Option<PathBuf>, response: ExtensionsListResponse) -> UiPicker {
    let entries = response.entries;
    let row = |item: &ExtensionEntry| PickerItem {
        section: match item.origin {
            ExtensionOrigin::User => Some("User".into()),
            ExtensionOrigin::Project => Some("Project".into()),
            ExtensionOrigin::BuiltIn => Some("Built in".into()),
            _ => None,
        },
        selection_verb: Some(if has_actions(item) {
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
    };
    let (built_in, own): (Vec<_>, Vec<_>) = entries.iter().partition(|entry| is_built_in(entry));
    let mut items: Vec<_> = own.into_iter().map(row).collect();
    items.push(PickerItem {
        selection_verb: Some("add"),
        detail: items.is_empty().then(|| "Extensions are small scripts that adjust shell commands or add notes for the model.".into()),
        ..PickerItem::new("Add extension…".into(), ADD.into())
    });
    items.extend(built_in.into_iter().map(row));
    overlay(
        "extensions",
        "Extensions",
        items,
        Page::List {
            workspace,
            project: response.project,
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

struct Permission {
    label: &'static str,
    value: String,
    previous: Option<String>,
}

// An approval compares against the last grant; an update compares against
// the installed copy, even when there has never been a grant.
pub(super) enum Previous<'a> {
    Approval(&'a Status),
    Installed(&'a ExtensionDefinition),
    None,
}

fn review(previous: Previous<'_>, definition: &ExtensionDefinition) -> Vec<Permission> {
    let old_guard = match previous {
        Previous::Installed(old) => Some(old.guard),
        _ => None,
    };
    let (runs, writes) = match previous {
        Previous::Approval(Status::PermissionsChanged { runs, writes })
        | Previous::Installed(ExtensionDefinition { runs, writes, .. }) => {
            (Some(runs.as_slice()), Some(writes.as_slice()))
        }
        Previous::Approval(_) | Previous::None => (None, None),
    };
    let row = |label, values: &[String], previous: Option<&[String]>| Permission {
        label,
        value: permission_list(values),
        previous: previous
            .filter(|old| *old != values)
            .map(|old| format!("(was: {})", permission_list(old))),
    };
    let mut rows = vec![
        row("Can run", &definition.runs, runs),
        row("Can write to", &definition.writes, writes),
    ];
    let (old_hosts, old_env) = match previous {
        Previous::Installed(old) => (Some(old.git_hosts.as_slice()), Some(old.env.as_slice())),
        _ => (None, None),
    };
    for (at, label, values, old) in [
        (1, "Passes to programs", &definition.env, old_env),
        (0, "Connects to", &definition.git_hosts, old_hosts),
    ] {
        if !values.is_empty() || old.is_some_and(|old| !old.is_empty()) {
            rows.insert(at, row(label, values, old));
        }
    }
    if definition.guard || old_guard == Some(true) {
        let answer = |yes| {
            if yes {
                rho_sessions::extensions::GUARD_ACTION
            } else {
                "no"
            }
        };
        rows.push(Permission {
            label: "Checks commands",
            value: answer(definition.guard).into(),
            previous: old_guard
                .filter(|v| *v != definition.guard)
                .map(|v| format!("(was: {})", answer(v))),
        });
    }
    rows
}

pub(super) fn confirmation(
    name: &str,
    entry: &ExtensionEntry,
    definition: &ExtensionDefinition,
) -> anyhow::Result<InlineChoice> {
    let status = &entry.status;
    // Anyone can give an extension any name.
    let location = entry.path.iter().map(|path| {
        let path = path.to_string_lossy();
        format!("Location: {}", path.escape_debug())
    });
    let mut lines: Vec<_> = location.collect();
    for row in review(Previous::Approval(status), definition) {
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
        lines.push(String::new());
        lines.push(WARNING.into());
    }
    if definition.guard {
        lines.push(String::new());
        lines.push(rho_sessions::extensions::GUARD_SCOPE.into());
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

pub(super) fn description(definition: &ExtensionDefinition) -> Option<DetailBlock> {
    (!definition.description.is_empty())
        .then(|| DetailBlock::Paragraph(definition.description.escape_debug().to_string()))
}

pub(super) fn permission_fields(
    definition: &ExtensionDefinition,
    previous: Previous<'_>,
) -> DetailBlock {
    DetailBlock::Fields(
        review(previous, definition)
            .into_iter()
            .map(|row| {
                let field = DetailField::new(row.label, row.value, DetailTone::Normal);
                match row.previous {
                    Some(note) => field.with_note(note),
                    None => field,
                }
            })
            .collect(),
    )
}

fn details(entry: &ExtensionEntry) -> DetailSheet {
    let mut blocks = vec![DetailBlock::Title {
        text: entry.display_name.escape_debug().to_string(),
        tag: Some(badge(&entry.status)),
    }];
    if entry
        .install
        .as_ref()
        .is_some_and(|install| install.script_changed)
    {
        blocks.push(DetailBlock::Error(
            "Local copy differs from the recorded source".into(),
        ));
    }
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
        blocks.extend(description(definition));
        blocks.push(permission_fields(
            definition,
            Previous::Approval(&entry.status),
        ));
        if !definition.runs.is_empty() {
            blocks.push(DetailBlock::Warning(WARNING.into()));
        }
    }
    blocks.push(DetailBlock::Rule);
    let mut fields = vec![DetailField::new(
        "Name in commands",
        entry.id.escape_debug().to_string(),
        DetailTone::Normal,
    )];
    if let Some(path) = &entry.path {
        fields.push(DetailField::new(
            "Location",
            path.to_string_lossy().escape_debug().to_string(),
            DetailTone::Normal,
        ));
    }
    if is_built_in(entry) {
        blocks.push(DetailBlock::Muted(rho_sessions::extensions::replace_hint(
            &entry.id,
        )));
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
