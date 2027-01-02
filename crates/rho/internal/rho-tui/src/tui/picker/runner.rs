//! Picker rendering and navigation on a caller-owned terminal.
//!
//! Callers that want pointer input hold mouse capture for the terminal. The
//! wheel scrolls the pane under the pointer, a click selects a nav row, a
//! double click submits it like Enter, and hover highlights the row.

use std::time::Instant;

use crossterm::event::{
    Event, KeyCode, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::layout::Position;

use super::{apply_picker_key, PickerKeyEffect, UiPicker};
use crate::{
    terminal_input::terminal_events::TerminalEvents,
    tui::{click_sequence::ClickSequence, DefaultTerminal},
};
use rho_sessions::keybindings::Keybindings;

/// Runs the picker until a row is submitted or it is cancelled. Paste goes to
/// the filter; submitting with no selected row keeps the picker open.
pub(super) async fn run(
    terminal: &mut DefaultTerminal,
    mut picker: UiPicker,
    keybindings: &Keybindings,
) -> anyhow::Result<Option<String>> {
    let mut events = TerminalEvents::new();
    let mut clicks = ClickSequence::default();
    let mut pointer = None;
    loop {
        terminal.draw(|frame| picker.draw_box(frame, frame.area(), pointer))?;
        let event = events.next().await?;
        if matches!(event, Event::Resize(_, _)) {
            crate::tui::repaint_every_row(terminal)?;
        }
        if let Event::Key(key) = &event {
            if key.kind != KeyEventKind::Press {
                continue;
            }
            if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
                return Ok(None);
            }
        }
        if let Event::Paste(text) = &event {
            for ch in text.chars().filter(|ch| !ch.is_control()) {
                picker.push_filter_char(ch);
            }
            continue;
        }
        if let Event::Mouse(mouse) = &event {
            pointer = Some(Position::new(mouse.column, mouse.row));
            if apply_mouse(&mut picker, *mouse, Instant::now(), &mut clicks) {
                if let Some(item) = picker.selected_item() {
                    return Ok(Some(item.value.clone()));
                }
            }
            continue;
        }
        if let Event::Key(key) = event {
            match apply_picker_key(&mut picker, key, /*space_confirms*/ false, keybindings) {
                PickerKeyEffect::Submit => {
                    if let Some(item) = picker.selected_item() {
                        return Ok(Some(item.value.clone()));
                    }
                }
                PickerKeyEffect::Escape => return Ok(None),
                PickerKeyEffect::None
                | PickerKeyEffect::Handled
                | PickerKeyEffect::ToggleFavorite
                | PickerKeyEffect::ToggleModelScope
                | PickerKeyEffect::SwitchScope
                | PickerKeyEffect::DeleteRow => {}
            }
        }
    }
}

/// Whether the event submits the selected row like Enter: the second click of
/// a double click on it.
fn apply_mouse(
    picker: &mut UiPicker,
    mouse: MouseEvent,
    now: Instant,
    clicks: &mut ClickSequence,
) -> bool {
    let at = Position::new(mouse.column, mouse.row);
    match (picker.point(mouse.kind, at), mouse.kind) {
        // The item keeps a double click from pairing two rows that share a
        // cell after the list moved.
        (Some(item), _) => clicks.register(now, mouse.column, mouse.row, item),
        (
            None,
            MouseEventKind::Down(MouseButton::Left)
            | MouseEventKind::ScrollUp
            | MouseEventKind::ScrollDown,
        ) => {
            clicks.cancel();
            false
        }
        (None, _) => false,
    }
}

#[cfg(test)]
#[path = "runner_tests.rs"]
mod tests;
