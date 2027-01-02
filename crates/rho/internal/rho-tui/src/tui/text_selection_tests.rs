use pretty_assertions::assert_eq;
use rho_tui_parts::SelectionPosition;

use super::*;

#[test]
fn excludes_code_block_copy_button_from_drag_selection() {
    // The rendered COPY span is matched against the theme's copy-button style,
    // so a concurrent theme switch would rewrite one side of that comparison.
    let mut fence_state = crate::tui::markdown::CodeFenceState::default();
    let lines =
        crate::tui::markdown::markdown_lines("```rust\nlet x = 1;\n```", 20, &mut fence_state);
    let mut selection = TextSelection::new(SelectionPosition { line: 0, column: 0 });
    selection.update(SelectionPosition {
        line: 1,
        column: 19,
    });

    assert_eq!(
        selection.selected_text_where(&lines, 0, |_| true, is_text),
        Some("RUST\nlet x = 1;".into())
    );
}
