use super::{
    picker::{DetailBlock, DetailSheet},
    theme::{list_themes, theme_display_name, Theme, ThemeEntry, THEME_TERMINAL_ID},
    PickerBadge, PickerBadgeTone, PickerItem, PickerLayout, UiPicker,
};

pub(super) fn theme_picker(current_id: &str) -> UiPicker {
    let current = {
        let trimmed = current_id.trim();
        if trimmed.is_empty() {
            Theme::committed_id()
        } else {
            trimmed.to_string()
        }
    };

    let entries = list_themes();
    // Retain resolved schemes so preview/apply do not re-read custom files.
    Theme::set_picker_catalog(&entries);

    let items = entries
        .into_iter()
        .map(|entry| {
            let (tone, detail, verb) = match &entry {
                ThemeEntry::Terminal => (PickerBadgeTone::Healthy, entry.detail().into(), "apply"),
                ThemeEntry::Fixed(_) => (
                    if entry.is_custom() {
                        PickerBadgeTone::Editable
                    } else {
                        PickerBadgeTone::Internal
                    },
                    entry.detail().into(),
                    "apply",
                ),
                ThemeEntry::Broken { .. } => (
                    PickerBadgeTone::Error,
                    DetailSheet {
                        blocks: vec![DetailBlock::Error(entry.detail())],
                    }
                    .into(),
                    "unavailable",
                ),
            };
            let applies = !matches!(entry, ThemeEntry::Broken { .. });
            let badge = if applies && entry.id() == current {
                PickerBadge {
                    text: "current".into(),
                    tone: PickerBadgeTone::Selected,
                }
            } else {
                PickerBadge {
                    text: entry.source_label().into(),
                    tone,
                }
            };
            PickerItem {
                detail: Some(detail),
                badge: Some(badge),
                selection_verb: Some(verb),
                // Configured, and named in the docs, by id.
                search_terms: vec![entry.id().to_owned()],
                ..PickerItem::new(entry.name().to_string(), entry.id().to_string())
            }
        })
        .collect::<Vec<_>>();

    let mut picker = UiPicker::theme("Theme", items)
        .with_layout(PickerLayout::Overlay)
        .with_confirm_verb("apply");
    if let Some(index) = picker.items.iter().position(|item| item.value == current) {
        picker.selected = index;
    } else if let Some(index) = picker
        .items
        .iter()
        .position(|item| item.value == THEME_TERMINAL_ID)
    {
        picker.selected = index;
    }
    picker
}

/// Shared display name for status / config badge.
pub(super) fn label_for_theme_id(id: &str) -> String {
    theme_display_name(id)
}
