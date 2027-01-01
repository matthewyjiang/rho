//! Terminal ownership for a picker without a conversation or provider.

use super::{
    runner, OverlayChrome, PickerBadge, PickerBadgePlacement, PickerBadgeTone, PickerDetail,
    PickerItem, PickerLayout, UiPicker,
};
use crate::tui::{keyboard_modes, mouse_capture, Theme};
use rho_sessions::keybindings::Keybindings;

/// A row of settings outside a conversation.
#[derive(Default)]
pub struct ConfigChoice {
    pub label: String,
    pub section: Option<String>,
    pub value: Option<String>,
    pub detail: Option<String>,
}

/// Returns the original index even after the user filters the rows.
pub async fn pick_config(
    title: &str,
    rows: Vec<ConfigChoice>,
    selected: usize,
) -> anyhow::Result<Option<usize>> {
    let items = rows
        .into_iter()
        .enumerate()
        .map(|(index, row)| PickerItem {
            section: row.section,
            badge: row.value.map(|text| PickerBadge {
                text,
                tone: PickerBadgeTone::Muted,
            }),
            detail: row.detail.map(PickerDetail::Text),
            ..PickerItem::new(row.label, index.to_string())
        })
        .collect();
    let mut picker = UiPicker::config(title, items)
        .with_layout(PickerLayout::Overlay)
        .with_badge_placement(PickerBadgePlacement::Column)
        .with_overlay_chrome(OverlayChrome {
            nav_keys_hint: "↑↓ items".into(),
            ..Default::default()
        })
        .with_confirm_verb("choose");
    picker.selected = selected.min(picker.items.len().saturating_sub(1));
    let settings = crate::tui::TuiSettings::load(&rho_other_agents::paths::rho_dir()?)?;
    Ok(select(picker, &settings.keybindings, &settings.theme)
        .await?
        .map(|value| value.parse())
        .transpose()?)
}

pub(in crate::tui) async fn select(
    picker: UiPicker,
    keybindings: &Keybindings,
    theme: &str,
) -> anyhow::Result<Option<String>> {
    let mut terminal = crate::tui::synced_backend::try_init(
        crate::tui::synced_backend::TerminalScreen::Alternate,
    )?;
    let _restore = RestoreTerminal {
        keyboard: Some(keyboard_modes::Enabled::acquire()),
        mouse_capture: mouse_capture::Guard::acquire(),
    };
    Theme::initialize_from_terminal();
    Theme::apply_committed(theme);
    runner::run(&mut terminal, picker, keybindings).await
}

/// Undo terminal modes in reverse order of acquisition, then leave the
/// alternate screen.
struct RestoreTerminal {
    keyboard: Option<keyboard_modes::Enabled>,
    mouse_capture: mouse_capture::Guard,
}

impl Drop for RestoreTerminal {
    fn drop(&mut self) {
        self.mouse_capture.release();
        if let Some(keyboard) = self.keyboard.take() {
            keyboard.release();
        }
        crate::tui::synced_backend::restore(crate::tui::synced_backend::TerminalScreen::Alternate);
    }
}
