use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use pretty_assertions::assert_eq;

use super::{Keybindings, ReservedComposerKey};

// Covers: remapping the cycle key must not silently shadow another shortcut,
// including modifier-insensitive Tab/scroll handlers, composer text and editing
// keys, while an omitted cycle key yields Alt+M to an existing binding and a
// remapped cycle key keeps the chord over undo and redo, which run last.
// Owner: keybinding configuration parsing
#[test]
fn permission_cycle_remaps_reject_collisions() {
    let cases = [
        ("cycle_permission_mode = \"alt+m\"", Ok(Some("alt+m"))),
        ("cycle_permission_mode = \"alt+n\"", Ok(Some("alt+n"))),
        ("cycle_permission_mode = \"ctrl+n\"", Ok(Some("ctrl+n"))),
        ("cycle_permission_mode = \"tab\"", Err(())),
        ("cycle_permission_mode = \"ctrl+tab\"", Err(())),
        ("cycle_permission_mode = \"alt+tab\"", Err(())),
        ("cycle_permission_mode = \"ctrl+alt+tab\"", Err(())),
        ("cycle_permission_mode = \"ctrl+shift+tab\"", Err(())),
        ("cycle_permission_mode = \"alt+shift+tab\"", Err(())),
        ("cycle_permission_mode = \"ctrl+alt+shift+tab\"", Err(())),
        ("cycle_permission_mode = \"pageup\"", Err(())),
        ("cycle_permission_mode = \"pagedown\"", Err(())),
        ("cycle_permission_mode = \"alt+pageup\"", Err(())),
        ("cycle_permission_mode = \"ctrl+shift+pagedown\"", Err(())),
        ("cycle_permission_mode = \"m\"", Err(())),
        ("cycle_permission_mode = \"shift+m\"", Err(())),
        ("cycle_permission_mode = \"?\"", Err(())),
        ("cycle_permission_mode = \"é\"", Err(())),
        ("cycle_permission_mode = \"ctrl+p\"", Err(())),
        ("cycle_permission_mode = \"alt+s\"", Err(())),
        ("cycle_permission_mode = \"ctrl+enter\"", Err(())),
        ("cycle_permission_mode = \"shift+tab\"", Err(())),
        ("cycle_permission_mode = \"alt+v\"", Err(())),
        ("cycle_permission_mode = \"enter\"", Err(())),
        ("cycle_permission_mode = \"shift+enter\"", Err(())),
        ("cycle_permission_mode = \"esc\"", Err(())),
        ("cycle_permission_mode = \"alt+esc\"", Err(())),
        ("cycle_permission_mode = \"backspace\"", Err(())),
        ("cycle_permission_mode = \"up\"", Err(())),
        (
            "cycle_permission_mode = \"ctrl+down\"",
            Ok(Some("ctrl+down")),
        ),
        ("", Ok(Some("alt+m"))),
        ("reset_conversation = \"alt+m\"", Ok(None)),
        ("toggle_tool_output = \"alt+m\"", Ok(None)),
        ("undo = \"alt+m\"", Ok(None)),
        ("cycle_permission_mode = \"ctrl+z\"", Ok(Some("ctrl+z"))),
        (
            "undo = \"ctrl+z\"\ncycle_permission_mode = \"ctrl+z\"",
            Ok(Some("ctrl+z")),
        ),
        (
            "reset_conversation = \"alt+m\"\ncycle_permission_mode = \"alt+m\"",
            Err(()),
        ),
        (
            "toggle_tool_output = \"alt+m\"\ncycle_permission_mode = \"alt+n\"",
            Ok(Some("alt+n")),
        ),
    ];
    for (text, expected) in cases {
        let parsed = toml::from_str::<Keybindings>(text)
            .map(|keys| keys.cycle_permission_mode.map(|key| key.to_string()))
            .map_err(|_| ());
        assert_eq!(parsed, expected.map(|key| key.map(str::to_owned)), "{text}");
    }
}

// Covers: the right panel key yields its default to a key another setting
// took, so no hint names a key that does something else, and an explicit
// clash fails loudly; between the two yielding keys the explicit one wins.
// Owner: keybinding configuration parsing
#[test]
fn right_panel_key_never_shadows_another_binding() {
    let both = |cycle: Option<&str>, background: Option<&str>| {
        Ok((cycle.map(str::to_owned), background.map(str::to_owned)))
    };
    let cases = [
        ("", both(Some("alt+m"), Some("alt+j"))),
        (
            "insert_newline = \"alt+j\"",
            both(Some("alt+m"), /*right panel*/ None),
        ),
        (
            "cycle_permission_mode = \"alt+j\"",
            both(Some("alt+j"), /*right panel*/ None),
        ),
        (
            "toggle_right_panel = \"alt+m\"",
            both(/*cycle*/ None, Some("alt+m")),
        ),
        // The name it had before.
        (
            "open_background = \"alt+m\"",
            both(/*cycle*/ None, Some("alt+m")),
        ),
        ("toggle_right_panel = \"ctrl+o\"", Err(())),
        ("toggle_right_panel = \"ctrl+z\"", Err(())),
        ("toggle_right_panel = \"tab\"", Err(())),
        (
            "cycle_permission_mode = \"alt+n\"\ntoggle_right_panel = \"alt+n\"",
            Err(()),
        ),
    ];
    for (text, expected) in cases {
        let parsed = toml::from_str::<Keybindings>(text)
            .map(|keys| {
                (
                    keys.cycle_permission_mode.map(|key| key.to_string()),
                    keys.toggle_right_panel.map(|key| key.to_string()),
                )
            })
            .map_err(|_| ());
        assert_eq!(parsed, expected, "{text}");
    }
}

// Covers: terminals report Shift+Tab as either Tab+Shift or BackTab, sometimes
// omitting Shift on BackTab; neither encoding may escape the reserved class.
// Owner: pure composer key classification (BackTab is not a config spelling)
#[test]
fn reserved_tab_events_normalize_shift() {
    for modifiers in [
        KeyModifiers::NONE,
        KeyModifiers::CONTROL,
        KeyModifiers::ALT,
        KeyModifiers::CONTROL | KeyModifiers::ALT,
    ] {
        for (code, modifiers, expected) in [
            (KeyCode::Tab, modifiers, ReservedComposerKey::TabCompletion),
            (
                KeyCode::Tab,
                modifiers | KeyModifiers::SHIFT,
                ReservedComposerKey::ReasoningCycle,
            ),
            (
                KeyCode::BackTab,
                modifiers,
                ReservedComposerKey::ReasoningCycle,
            ),
            (
                KeyCode::BackTab,
                modifiers | KeyModifiers::SHIFT,
                ReservedComposerKey::ReasoningCycle,
            ),
        ] {
            let key = KeyEvent::new(code, modifiers);
            assert_eq!(
                ReservedComposerKey::from_key(key),
                Some(expected),
                "{key:?}"
            );
        }
    }
}

// Covers: a config that already uses Ctrl+T, for any binding, still loads and
// keeps its key there, and the left panel then has none; setting both to one key is
// an error, as is a key the composer needs.
// Owner: keybinding configuration parsing
#[test]
fn left_panel_key_yields_to_configs_that_use_it() {
    let both = |cycle: Option<&str>, sessions: Option<&str>| {
        Ok((cycle.map(str::to_owned), sessions.map(str::to_owned)))
    };
    let cases = [
        ("", both(Some("alt+m"), Some("ctrl+t"))),
        ("open_editor = \"ctrl+t\"", both(Some("alt+m"), None)),
        ("undo = \"ctrl+t\"", both(Some("alt+m"), None)),
        (
            "cycle_permission_mode = \"ctrl+t\"",
            both(Some("ctrl+t"), None),
        ),
        ("toggle_left_panel = \"alt+m\"", both(None, Some("alt+m"))),
        // The name it had before.
        ("open_sessions = \"alt+m\"", both(None, Some("alt+m"))),
        (
            "open_editor = \"ctrl+t\"\ntoggle_left_panel = \"alt+t\"",
            both(Some("alt+m"), Some("alt+t")),
        ),
        (
            "open_editor = \"ctrl+t\"\ntoggle_left_panel = \"ctrl+t\"",
            Err(()),
        ),
        (
            "cycle_permission_mode = \"alt+t\"\ntoggle_left_panel = \"alt+t\"",
            Err(()),
        ),
        ("toggle_left_panel = \"tab\"", Err(())),
    ];
    for (text, expected) in cases {
        let parsed = toml::from_str::<Keybindings>(text)
            .map(|keys| {
                (
                    keys.cycle_permission_mode.map(|key| key.to_string()),
                    keys.toggle_left_panel.map(|key| key.to_string()),
                )
            })
            .map_err(|_| ());
        assert_eq!(parsed, expected, "{text}");
    }
}

// Covers: the keys that move through the transcript yield their defaults to
// a config that already gives one to another binding, undo included.
// Owner: keybinding configuration parsing
#[test]
fn transcript_keys_yield_a_default_another_binding_has() {
    for (text, expected) in [
        (
            "",
            [
                Some("ctrl+home"),
                Some("alt+pageup"),
                Some("alt+pagedown"),
                Some("alt+o"),
            ],
        ),
        (
            "toggle_tool_output = \"alt+o\"\nundo = \"alt+pageup\"",
            [Some("ctrl+home"), None, Some("alt+pagedown"), None],
        ),
        (
            "toggle_tool_output = \"alt+o\"\nselect_card = \"ctrl+o\"",
            [
                Some("ctrl+home"),
                Some("alt+pageup"),
                Some("alt+pagedown"),
                Some("ctrl+o"),
            ],
        ),
    ] {
        let keys = toml::from_str::<Keybindings>(text).unwrap();
        let bound = [
            keys.jump_to_top,
            keys.previous_message,
            keys.next_message,
            keys.select_card,
        ]
        .map(|key| key.map(|key| key.to_string()));
        assert_eq!(bound, expected.map(|key| key.map(str::to_owned)), "{text}");
    }
}
