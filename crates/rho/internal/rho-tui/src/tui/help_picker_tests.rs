use ratatui::layout::Rect;
use rho_sessions::keybindings::{EditingMode, Keybindings};

use super::{super::picker::picker_overlay_frame, help_picker};

// Covers: people choose by the name beside a key, so neither may be cut in an
// 80-column terminal.
// Owner: pure logic (help rows at a width).
#[test]
fn no_shortcut_is_cut_off_at_80_columns() {
    let mut cut = Vec::new();
    for editing_mode in [EditingMode::Default, EditingMode::Vim] {
        let mut help = help_picker(&Keybindings {
            editing_mode,
            ..Keybindings::default()
        });
        for _ in 0..help.items.len() {
            let item = help.selected_item().unwrap();
            let (key, name) = (&item.label, &item.badge.as_ref().unwrap().text);
            let frame = picker_overlay_frame(&help, Rect::new(0, 0, 80, 24)).unwrap();
            let whole = frame.lines.iter().any(|line| {
                let line: String = line.spans.iter().map(|span| &*span.content).collect();
                line.contains(&format!("→ {key} ")) && line.contains(&format!(" {name}"))
            });
            if !whole {
                cut.push(format!("{key} {name}"));
            }
            help.select_next();
        }
    }
    assert!(cut.is_empty(), "cut off: {cut:#?}");
}
