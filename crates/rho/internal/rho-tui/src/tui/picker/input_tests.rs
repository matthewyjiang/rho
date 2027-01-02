use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyEventState, KeyModifiers};
use pretty_assertions::assert_eq;

use super::{
    super::{boxed::tests::screen, PickerAction, PickerItem, PickerKeyHints, UiPicker},
    apply_picker_key, PickerKeyEffect,
};

fn keys() -> rho_sessions::keybindings::Keybindings {
    rho_sessions::keybindings::Keybindings::default()
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent {
        code,
        modifiers: KeyModifiers::NONE,
        kind: KeyEventKind::Press,
        state: KeyEventState::NONE,
    }
}

fn item(label: &str) -> PickerItem {
    PickerItem::new(label.into(), label.into())
}

// Covers: shifted letters must reach the filter; crossterm reports uppercase
// with SHIFT set, and generated titles are Title Case.
// Owner: tui picker key dispatch
#[test]
fn filter_accepts_shift_modified_characters() {
    let mut picker = UiPicker::new("attach", vec![item("Quoted Title")], PickerAction::Config);
    let mut shift = key(KeyCode::Char('Q'));
    shift.modifiers = KeyModifiers::SHIFT;

    let effect = apply_picker_key(&mut picker, shift, /*space_confirms*/ false, &keys());

    assert_eq!(effect, PickerKeyEffect::Handled);
    assert_eq!(picker.filter, "Q");

    let mut ctrl = key(KeyCode::Char('q'));
    ctrl.modifiers = KeyModifiers::CONTROL;
    let effect = apply_picker_key(&mut picker, ctrl, /*space_confirms*/ false, &keys());
    assert_eq!(effect, PickerKeyEffect::None);
    assert_eq!(picker.filter, "Q");
}

// Covers: Tab completes the selected row only when Tab is bound to
// CompleteFilter; without a binding it leaves the filter alone.
// Owner: tui picker key dispatch
#[test]
fn tab_completes_filter_when_tab_complete_enabled() {
    let mut picker = UiPicker::new(
        "select model",
        vec![item("openai/gpt-5.5")],
        PickerAction::SelectModel,
    )
    .with_key_hints(PickerKeyHints {
        pin_toggle: None,
        scope_toggle: None,
        tab: super::TabKey::CompleteFilter,
        ..Default::default()
    });
    picker.filter = "gpt".into();

    let effect = apply_picker_key(
        &mut picker,
        key(KeyCode::Tab),
        /*space_confirms*/ false,
        &keys(),
    );

    assert_eq!(effect, PickerKeyEffect::Handled);
    assert_eq!(picker.filter, "openai/gpt-5.5");

    let mut unbound = UiPicker::new("Config", vec![item("mode")], PickerAction::Config);
    unbound.filter = "mo".into();
    let effect = apply_picker_key(
        &mut unbound,
        key(KeyCode::Tab),
        /*space_confirms*/ true,
        &keys(),
    );
    assert_eq!(effect, PickerKeyEffect::None);
    assert_eq!(unbound.filter, "mo");
}

// Covers: model pickers must treat Ctrl-O as a scope toggle, not a dead key
// or a filter character.
// Owner: tui picker key dispatch
#[test]
fn ctrl_o_toggles_model_scope_when_enabled() {
    let mut picker = UiPicker::new(
        "select model",
        vec![item("openai/gpt-5.5")],
        PickerAction::SelectModel,
    )
    .with_key_hints(PickerKeyHints {
        pin_toggle: Some("Ctrl+P".into()),
        scope_toggle: Some("Ctrl+O".into()),
        tab: super::TabKey::CompleteFilter,
        ..Default::default()
    });
    let mut key = key(KeyCode::Char('o'));
    key.modifiers = KeyModifiers::CONTROL;

    assert_eq!(
        apply_picker_key(&mut picker, key, /*space_confirms*/ false, &keys()),
        PickerKeyEffect::ToggleModelScope
    );

    picker.key_hints.scope_toggle = None;
    assert_eq!(
        apply_picker_key(&mut picker, key, /*space_confirms*/ false, &keys()),
        PickerKeyEffect::None
    );
}

fn overlay_picker_with_detail() -> UiPicker {
    let mut first = item("alpha");
    first.detail = Some(
        (0..40)
            .map(|i| format!("line {i}"))
            .collect::<Vec<_>>()
            .join("\n")
            .into(),
    );
    let mut second = item("beta");
    second.detail = Some("short".into());
    UiPicker::new("agents", vec![first, second], PickerAction::ViewAgent)
        .with_layout(super::super::PickerLayout::Overlay)
}

// Covers: both panes of a box must scroll from the keyboard; ←/→ moves the
// focus and Up/Down/PgUp/PgDn/Home/End act on the focused pane.
// Owner: tui picker key dispatch
#[test]
fn overlay_focus_routes_scrolling_to_both_panes() {
    let mut picker = overlay_picker_with_detail();
    let mut press = |code: KeyCode| {
        apply_picker_key(
            &mut picker,
            key(code),
            /*space_confirms*/ false,
            &keys(),
        );
        let rows = screen(&mut picker, 100, 24);
        let top = rows.iter().find_map(|row| {
            let (_, line) = row.split_once("line ")?;
            line.split_whitespace().next()?.parse::<usize>().ok()
        });
        (picker.selected, top)
    };
    for (code, expected) in [
        (KeyCode::Home, (0, Some(0))),
        // The rows have the keys first. The second has a short detail.
        (KeyCode::Down, (1, None)),
        (KeyCode::Up, (0, Some(0))),
        (KeyCode::PageDown, (1, None)),
        (KeyCode::Home, (0, Some(0))),
        (KeyCode::Right, (0, Some(0))),
        (KeyCode::Down, (0, Some(1))),
        (KeyCode::PageDown, (0, Some(13))),
        (KeyCode::End, (0, Some(28))),
        (KeyCode::Up, (0, Some(27))),
        (KeyCode::Left, (0, Some(27))),
        (KeyCode::Down, (1, None)),
    ] {
        assert_eq!(press(code), expected, "{code:?}");
    }
}

// Covers: ←/→ must keep typing into the filter for pickers without a detail
// pane instead of becoming dead keys.
// Owner: tui picker key dispatch
#[test]
fn pane_focus_keys_are_inert_without_detail() {
    let mut picker = UiPicker::new("plain", vec![item("one")], PickerAction::Config);
    let effect = apply_picker_key(
        &mut picker,
        key(KeyCode::Right),
        /*space_confirms*/ false,
        &keys(),
    );
    assert_eq!(effect, PickerKeyEffect::None);
    assert!(!picker.detail_pane_focused());
}
