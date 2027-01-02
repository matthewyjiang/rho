use std::time::Instant;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEventKind};
use ratatui::layout::Position;

use super::{view::OverlayFocus, TabKey, UiPicker};
use crate::tui::{app_state::PointerAction, App, ComposerMode, DefaultTerminal};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::tui) enum PickerKeyEffect {
    None,
    Handled,
    Submit,
    Escape,
    ToggleFavorite,
    ToggleModelScope,
    /// Tab on a page with a [`super::PickerScope`].
    SwitchScope,
    DeleteRow,
}

/// A page of the focused pane, as tall as it was last drawn.
fn apply_page_key(picker: &mut UiPicker, direction: isize) {
    if picker.detail_pane_focused() {
        picker.view.detail.scroll.page(direction);
    } else {
        let rows = picker.view.list.height().max(1) as isize;
        picker.select_by_offset(direction.saturating_mul(rows));
    }
}

pub(in crate::tui) fn apply_picker_key(
    picker: &mut UiPicker,
    key: KeyEvent,
    space_confirms: bool,
    keybindings: &rho_sessions::keybindings::Keybindings,
) -> PickerKeyEffect {
    // Model-list keys reuse the composer bindings so a rebind moves both, and
    // are checked before the tuple match so a rebind onto a plain character
    // cannot be swallowed by the filter arm.
    if picker.key_hints.pin_toggle.is_some() && keybindings.cycle_pinned_model.matches(key) {
        return PickerKeyEffect::ToggleFavorite;
    }
    if picker.key_hints.scope_toggle.is_some() && keybindings.toggle_tool_output.matches(key) {
        return PickerKeyEffect::ToggleModelScope;
    }
    match (key.modifiers, key.code) {
        (KeyModifiers::NONE, KeyCode::Up) => {
            if picker.detail_pane_focused() {
                picker.view.detail.scroll.by(-1);
            } else {
                picker.select_previous();
            }
            PickerKeyEffect::Handled
        }
        (KeyModifiers::NONE, KeyCode::Down) => {
            if picker.detail_pane_focused() {
                picker.view.detail.scroll.by(1);
            } else {
                picker.select_next();
            }
            PickerKeyEffect::Handled
        }
        (KeyModifiers::NONE, KeyCode::Left) if picker.has_scrollable_detail() => {
            picker.view.focus = OverlayFocus::Nav;
            PickerKeyEffect::Handled
        }
        (KeyModifiers::NONE, KeyCode::Right) if picker.has_scrollable_detail() => {
            picker.view.focus = OverlayFocus::Detail;
            PickerKeyEffect::Handled
        }
        (KeyModifiers::NONE, KeyCode::PageUp) => {
            if picker.is_overlay() {
                apply_page_key(picker, -1);
            }
            PickerKeyEffect::Handled
        }
        (KeyModifiers::NONE, KeyCode::PageDown) => {
            if picker.is_overlay() {
                apply_page_key(picker, 1);
            }
            PickerKeyEffect::Handled
        }
        (KeyModifiers::NONE, KeyCode::Home) => {
            if picker.detail_pane_focused() {
                picker.view.detail.scroll.by(isize::MIN);
            } else if picker.is_overlay() {
                picker.select_first_match();
            }
            PickerKeyEffect::Handled
        }
        (KeyModifiers::NONE, KeyCode::End) => {
            if picker.detail_pane_focused() {
                picker.view.detail.scroll.by(isize::MAX);
            } else if picker.is_overlay() {
                picker.select_last_match();
            }
            PickerKeyEffect::Handled
        }
        (KeyModifiers::NONE, KeyCode::Tab) => match picker.key_hints.tab {
            TabKey::None => PickerKeyEffect::None,
            TabKey::CompleteFilter => {
                picker.complete_filter();
                PickerKeyEffect::Handled
            }
            TabKey::SwitchScope => PickerKeyEffect::SwitchScope,
        },
        (KeyModifiers::NONE, KeyCode::Backspace) => {
            picker.pop_filter_char();
            PickerKeyEffect::Handled
        }
        (KeyModifiers::NONE, KeyCode::Delete) if picker.key_hints.row_delete => {
            PickerKeyEffect::DeleteRow
        }
        (KeyModifiers::NONE, KeyCode::Char(' ')) if space_confirms => PickerKeyEffect::Submit,
        (KeyModifiers::NONE | KeyModifiers::SHIFT, KeyCode::Char(ch)) => {
            picker.push_filter_char(ch);
            PickerKeyEffect::Handled
        }
        (KeyModifiers::NONE, KeyCode::Enter) => PickerKeyEffect::Submit,
        (_, KeyCode::Esc) => PickerKeyEffect::Escape,
        _ => PickerKeyEffect::None,
    }
}

impl App {
    /// The wheel over a list in the message box steps its selection, as the
    /// list has no scrolling of its own. `false` without one.
    pub(in crate::tui) fn wheel_inline_picker(&mut self, kind: MouseEventKind) -> bool {
        let ComposerMode::Picker(picker) = self.input_ui.composer_mut() else {
            return false;
        };
        let step = match kind {
            MouseEventKind::ScrollUp => -1,
            MouseEventKind::ScrollDown => 1,
            _ => return false,
        };
        if picker.is_overlay() {
            return false;
        }
        picker.select_by_offset(step);
        self.preview_selected_theme_if_active();
        true
    }

    /// An open box takes every pointer event, also beside it, so the chat
    /// behind it never scrolls or selects by accident. A click selects a row,
    /// and a second one on it submits it like Enter.
    pub(in crate::tui) fn handle_picker_mouse(
        &mut self,
        kind: MouseEventKind,
        at: Position,
        now: Instant,
    ) {
        let ComposerMode::Picker(picker) = self.input_ui.composer_mut() else {
            return;
        };
        let clicked = picker.point(kind, at);
        if kind != MouseEventKind::Down(MouseButton::Left) {
            return;
        }
        match clicked {
            Some(item) => {
                self.preview_selected_theme_if_active();
                // The item keeps a double click from pairing two rows that
                // share a cell after the list moved.
                if self.input_ui.register_pointer_click(now, at.x, at.y, item) {
                    self.input_ui
                        .request_pointer_action(PointerAction::SubmitPicker);
                }
            }
            None => self.input_ui.cancel_pointer_click_sequence(),
        }
    }

    pub(in crate::tui) async fn handle_picker_key(
        &mut self,
        key: KeyEvent,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<bool> {
        if !matches!(self.input_ui.composer(), ComposerMode::Picker(_)) {
            return Ok(false);
        }
        if self.toggle_attach_filter_if_requested(key) {
            return Ok(true);
        }

        let space_confirms = self.picker_space_confirms_selection();
        let keybindings = self.info.runtime.keybindings.clone();
        let effect = {
            let ComposerMode::Picker(picker) = self.input_ui.composer_mut() else {
                return Ok(false);
            };
            apply_picker_key(picker, key, space_confirms, &keybindings)
        };

        match effect {
            PickerKeyEffect::None => Ok(true),
            PickerKeyEffect::Handled => {
                self.input_ui.clear_paste_burst();
                self.ctrl_c_streak = 0;
                self.preview_selected_theme_if_active();
                Ok(true)
            }
            PickerKeyEffect::Submit => {
                self.input_ui.clear_paste_burst();
                self.ctrl_c_streak = 0;
                self.submit_picker_selection(terminal).await?;
                Ok(true)
            }
            PickerKeyEffect::Escape => {
                self.handle_picker_escape(/*running*/ false)?;
                if self.message_focused() {
                    self.reconcile_auto_classifier_gate()?;
                }
                self.input_ui.clear_paste_burst();
                self.ctrl_c_streak = 0;
                Ok(true)
            }
            PickerKeyEffect::ToggleFavorite => {
                self.input_ui.clear_paste_burst();
                self.ctrl_c_streak = 0;
                self.toggle_selected_model_favorite()?;
                Ok(true)
            }
            PickerKeyEffect::ToggleModelScope => {
                self.input_ui.clear_paste_burst();
                self.ctrl_c_streak = 0;
                self.toggle_model_picker_scope()?;
                Ok(true)
            }
            PickerKeyEffect::SwitchScope => {
                self.input_ui.clear_paste_burst();
                self.ctrl_c_streak = 0;
                self.switch_config_scope();
                Ok(true)
            }
            PickerKeyEffect::DeleteRow => {
                self.input_ui.clear_paste_burst();
                self.ctrl_c_streak = 0;
                self.apply_picker_row_delete()?;
                Ok(true)
            }
        }
    }

    pub(in crate::tui) async fn handle_running_picker_key(
        &mut self,
        key: KeyEvent,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<bool> {
        if !matches!(self.input_ui.composer(), ComposerMode::Picker(_)) {
            return Ok(false);
        }
        if self.toggle_attach_filter_if_requested(key) {
            return Ok(true);
        }

        let space_confirms = self.picker_space_confirms_selection();
        let keybindings = self.info.runtime.keybindings.clone();
        let effect = {
            let ComposerMode::Picker(picker) = self.input_ui.composer_mut() else {
                return Ok(false);
            };
            apply_picker_key(picker, key, space_confirms, &keybindings)
        };

        match effect {
            PickerKeyEffect::None => Ok(true),
            PickerKeyEffect::Handled => {
                self.preview_selected_theme_if_active();
                Ok(true)
            }
            PickerKeyEffect::Submit => {
                self.submit_picker_selection_during_turn(terminal).await?;
                Ok(true)
            }
            PickerKeyEffect::Escape => {
                // Startup Auto classifier repair is idle-only. Cancel may mark a
                // pending demote; the next idle reconcile applies it with a runtime.
                self.handle_picker_escape(/*running*/ true)?;
                Ok(true)
            }
            PickerKeyEffect::ToggleFavorite => {
                self.toggle_selected_model_favorite()?;
                Ok(true)
            }
            PickerKeyEffect::ToggleModelScope => {
                self.toggle_model_picker_scope()?;
                Ok(true)
            }
            PickerKeyEffect::SwitchScope => {
                self.switch_config_scope();
                Ok(true)
            }
            PickerKeyEffect::DeleteRow => {
                // Row deletes are idle-only, like session and agent editing.
                self.set_status("deleting is unavailable while a model turn is running");
                Ok(true)
            }
        }
    }
}

#[cfg(test)]
#[path = "input_tests.rs"]
mod tests;
