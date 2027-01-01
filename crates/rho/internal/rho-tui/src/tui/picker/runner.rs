//! Picker rendering and navigation on a caller-owned terminal.
//!
//! Callers that want pointer input hold mouse capture for the terminal. The
//! wheel scrolls the pane under the pointer, a click selects a nav row, a
//! double click submits it like Enter, and hover highlights the row.

use std::time::Instant;

use crate::tui::DefaultTerminal;
use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers, MouseEvent};
use ratatui::widgets::{Clear, Paragraph};

use super::{
    apply_picker_key, input::apply_overlay_pointer, overlay_scroll_targets, picker_overlay_frame,
    OverlayHits, PickerKeyEffect, PickerMouseEvent, UiPicker,
};
use crate::{
    terminal_input::terminal_events::TerminalEvents,
    tui::{click_sequence::ClickSequence, Theme},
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
    loop {
        let mut hits = None;
        terminal.draw(|frame| {
            let area = frame.area();
            frame.render_widget(Clear, area);
            if let Some(overlay) = picker_overlay_frame(&picker, area) {
                hits = Some(overlay.hits);
                frame.render_widget(
                    Paragraph::new(overlay.lines).style(Theme::text()),
                    overlay.outer,
                );
                if let Some(cursor) = overlay.cursor {
                    frame.set_cursor_position(cursor);
                }
            }
        })?;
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
            let Some(hits) = hits else {
                continue;
            };
            let effect = apply_mouse(&mut picker, &hits, *mouse, Instant::now(), &mut clicks);
            match effect {
                MouseEffect::Submit => {
                    if let Some(item) = picker.selected_item() {
                        return Ok(Some(item.value.clone()));
                    }
                }
                MouseEffect::None => {}
            }
            continue;
        }
        if let Event::Key(key) = event {
            let targets = overlay_scroll_targets(&picker, terminal);
            match apply_picker_key(
                &mut picker,
                key,
                targets,
                /*space_confirms*/ false,
                keybindings,
            ) {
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

/// What a pointer event asks the runner to do after updating the picker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MouseEffect {
    None,
    /// Return the selected row, like Enter.
    Submit,
}

/// Adapts a terminal pointer event to the shared overlay policy
/// ([`apply_overlay_pointer`]) and pairs nav-row clicks into a double click.
fn apply_mouse(
    picker: &mut UiPicker,
    hits: &OverlayHits,
    mouse: MouseEvent,
    now: Instant,
    clicks: &mut ClickSequence,
) -> MouseEffect {
    let Some(event) = PickerMouseEvent::from_kind(mouse.kind, now) else {
        return MouseEffect::None;
    };
    let clicked = apply_overlay_pointer(picker, hits, event, mouse.column, mouse.row);
    match event {
        PickerMouseEvent::Click(_) => match clicked {
            // The item keeps a double click from pairing two rows that share
            // a cell after the nav window moved.
            Some(item) if clicks.register(now, mouse.column, mouse.row, item) => {
                MouseEffect::Submit
            }
            Some(_) => MouseEffect::None,
            None => {
                clicks.cancel();
                MouseEffect::None
            }
        },
        PickerMouseEvent::Wheel(_) => {
            clicks.cancel();
            MouseEffect::None
        }
        PickerMouseEvent::Drag | PickerMouseEvent::Release | PickerMouseEvent::Move => {
            MouseEffect::None
        }
    }
}

#[cfg(test)]
#[path = "runner_tests.rs"]
mod tests;
