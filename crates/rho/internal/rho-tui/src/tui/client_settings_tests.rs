use pretty_assertions::assert_eq;

use super::{TuiSettings, TUI_SETTINGS};
use rho_sessions::config::{default_fits_kind, upgrade_2x, IconMode, StreamingMode};
use rho_sessions::keybindings::{EditingMode, Keybindings};

fn write(dir: &std::path::Path, relative: &str, text: &str) {
    let path = dir.join(relative);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

// Covers: the TUI reads its client settings and its local theme and chords
// from their own files, with defaults for anything unset. A setting rho has
// removed since the file was written does not keep it from loading.
// Owner: TUI settings
#[test]
fn loads_client_and_local_files() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "clients/tui.toml",
        "zen_mode = true\ncache_miss_notices = true\noutput_streaming = \"paragraph\"\nprompt_history_limit = 0\nediting_mode = \"vim\"\n",
    );
    write(
        dir.path(),
        "tui.toml",
        "theme = \" dracula \"\n[keybindings]\nopen_editor = \"ctrl+e\"\n",
    );

    let mut keybindings = toml::from_str::<Keybindings>("open_editor = \"ctrl+e\"\n").unwrap();
    keybindings.editing_mode = EditingMode::Vim;
    let expected = TuiSettings {
        zen_mode: true,
        output_streaming: StreamingMode::Paragraph,
        prompt_history_limit: 0,
        theme: "dracula".into(),
        keybindings,
        ..TuiSettings::default()
    };
    assert_eq!(TuiSettings::load(dir.path()).unwrap(), expected);

    // Rho 4.0 puts both in one file.
    let [client, local] = ["clients/tui.toml", "tui.toml"]
        .map(|name| std::fs::read_to_string(dir.path().join(name)).unwrap());
    std::fs::remove_dir_all(dir.path().join("clients")).unwrap();
    write(dir.path(), "tui.toml", &format!("{client}{local}"));
    assert_eq!(TuiSettings::load(dir.path()).unwrap(), expected);
}

// Covers: the display, update-check and keybinding values of a home rho 2.x
// saved reach the TUI from the files the upgrade writes.
// Owner: TUI settings
#[test]
fn an_upgraded_2x_home_keeps_its_client_settings() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "config.toml",
        include_str!("../../../rho-sessions/src/fixtures/config-saved-by-2x.toml"),
    );
    upgrade_2x(&dir.path().join("config.toml"), dir.path(), |_, _| {
        panic!("this home holds no plaintext key")
    })
    .unwrap()
    .expect("the file holds 2.x keys");

    let mut keybindings = toml::from_str::<Keybindings>(
        "queue_prompt = \"alt+q\"\nmanage_pending_input = \"alt+p\"\nundo = \"ctrl+u\"\n",
    )
    .unwrap();
    keybindings.editing_mode = EditingMode::Vim;
    assert_eq!(
        TuiSettings::load(dir.path()).unwrap(),
        TuiSettings {
            zen_mode: true,
            show_reasoning_output: false,
            output_streaming: StreamingMode::Paragraph,
            show_header_hints: false,
            notifications: false,
            // 2.x had none.
            window_title: true,
            max_tool_output_lines: 25,
            prompt_history_limit: 500,
            check_for_updates: false,
            theme: "nord".into(),
            keybindings,
            minimal_mode: false,
            icons: IconMode::Auto,
        }
    );
}

// Covers: a missing directory is the defaults, not an error.
// Owner: TUI settings
#[test]
fn missing_files_are_the_defaults() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(
        TuiSettings::load(&dir.path().join("absent")).unwrap(),
        TuiSettings::default()
    );
}

// Covers: a bad client value fails startup with the key, limit, and place
// instead of being clamped.
// Owner: TUI settings
#[test]
fn bad_client_settings_are_rejected() {
    for (text, expected) in [
        (
            "prompt_history_limit = 10001\n",
            "`prompt_history_limit`: must be at most 10000 (line 1, column 24)",
        ),
        (
            "zen_mod = true\n",
            "unknown key `zen_mod`; did you mean `zen_mode`? (line 1, column 1)",
        ),
        (
            "max_tool_output_lines = 0\n",
            "`max_tool_output_lines`: must be at least 1 (line 1, column 25)",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "clients/tui.toml", text);
        let path = dir.path().join("clients").join("tui.toml");
        assert_eq!(
            format!("{:#}", TuiSettings::load(dir.path()).unwrap_err()),
            format!("invalid {}:\n{expected}", path.display()),
            "{text}"
        );
    }
}

// Covers: a key a newer Rho wrote keeps the terminal from starting, or takes
// the settings beside it along.
// Owner: TUI settings
#[test]
fn unknown_keys_are_ignored() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "tui.toml",
        "newer = 1\ntheme = \"nord\"\n[keybindings]\nnewer = \"ctrl+y\"\nopen_editor = \"ctrl+e\"\n",
    );
    write(
        dir.path(),
        "clients/tui.toml",
        "newer = 1\nzen_mode = true\n",
    );
    assert_eq!(
        TuiSettings::load(dir.path()).unwrap(),
        TuiSettings {
            zen_mode: true,
            theme: "nord".into(),
            keybindings: toml::from_str("open_editor = \"ctrl+e\"\n").unwrap(),
            ..TuiSettings::default()
        }
    );
}

// Covers: saving a theme changes only the `theme` of `tui.toml`, comments
// and chords kept, creates a missing file, and leaves one that is not TOML
// as it was.
// Owner: TUI settings
#[test]
fn a_saved_theme_keeps_the_rest_of_the_file() {
    let chords = "# mine\n[keybindings]\nsearch_transcript = \"ctrl+f\" # keep\n";
    for (before, saved, after) in [
        (None, true, "theme = \"nord\"\n".to_owned()),
        (
            Some("theme = \"dracula\" # dark\n".to_owned()),
            true,
            "theme = \"nord\" # dark\n".to_owned(),
        ),
        (
            Some(chords.to_owned()),
            true,
            format!("theme = \"nord\"\n{chords}"),
        ),
        (
            Some("theme = \n".to_owned()),
            false,
            "theme = \n".to_owned(),
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        if let Some(before) = &before {
            write(dir.path(), "tui.toml", before);
        }
        let result = super::save_theme(dir.path(), "nord").is_ok();
        let text = std::fs::read_to_string(dir.path().join("tui.toml")).unwrap();
        assert_eq!((result, text), (saved, after), "{before:?}");
    }
}

// Covers: a declared range or choice list that rejects the setting's own
// default would fail the TUI's startup once the default is written.
// Owner: TUI settings
#[test]
fn every_client_default_fits_its_kind() {
    assert_eq!(
        TUI_SETTINGS
            .iter()
            .map(|setting| setting.spec())
            .filter(|spec| !default_fits_kind(spec))
            .map(|spec| spec.key.to_string())
            .collect::<Vec<_>>(),
        Vec::<String>::new()
    );
}

// Covers: the old ctrl+g jump binding migrates off the editor key, explicit
// distinct bindings are kept, and an explicit collision fails the load.
// Owner: TUI settings
#[test]
fn editor_and_jump_shortcut_conflict_policy() {
    for (chords, expected) in [
        ("jump_to_bottom = \"ctrl+g\"", Some(("ctrl+g", "ctrl+end"))),
        (
            "open_editor = \"alt+e\"\njump_to_bottom = \"ctrl+g\"",
            Some(("alt+e", "ctrl+g")),
        ),
        (
            "open_editor = \"ctrl+g\"\njump_to_bottom = \"ctrl+g\"",
            None,
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path(),
            "tui.toml",
            &format!("[keybindings]\n{chords}\n"),
        );

        let loaded = TuiSettings::load(dir.path()).ok().map(|settings| {
            (
                settings.keybindings.open_editor.to_string(),
                settings.keybindings.jump_to_bottom.to_string(),
            )
        });
        assert_eq!(
            loaded,
            expected.map(|(editor, jump)| (editor.to_owned(), jump.to_owned())),
            "{chords}"
        );
    }
}

// Covers: the values a daemon serves for the `tui` client become the TUI's
// settings through the same codec as the file; the local theme stays, and a
// value of the wrong kind keeps the current setting instead of a default.
// Owner: TUI settings
#[test]
fn served_client_values_replace_client_settings() {
    use rho_protocol::{SettingEntry, SettingKey, SettingValue, ValueSource};

    let current = TuiSettings {
        theme: "nord".into(),
        max_tool_output_lines: 25,
        ..TuiSettings::default()
    };
    let served = |value| SettingEntry {
        value: Some(value),
        source: ValueSource::Global,
    };
    let values = [
        ("zen_mode", served(SettingValue::Bool(true))),
        (
            "output_streaming",
            served(SettingValue::Text("paragraph".into())),
        ),
        ("editing_mode", served(SettingValue::Text("vim".into()))),
        ("prompt_history_limit", served(SettingValue::Integer(7))),
        // The wrong kind for an integer.
        (
            "max_tool_output_lines",
            served(SettingValue::Text("many".into())),
        ),
    ]
    .into_iter()
    .map(|(key, entry)| (SettingKey::new(key), entry))
    .collect();

    let mut expected = current.clone();
    expected.zen_mode = true;
    expected.output_streaming = StreamingMode::Paragraph;
    expected.keybindings.editing_mode = EditingMode::Vim;
    expected.prompt_history_limit = 7;
    assert_eq!(current.with_client_values(&values), expected);
}

// Covers: chords someone saves in `tui.toml` while rho saves a theme there
// stay, and the save says it did not happen.
// Owner: TUI settings
#[test]
fn a_theme_never_replaces_an_edit_saved_meanwhile() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "tui.toml", "theme = \"dracula\"\n");
    let path = dir.path().join("tui.toml");
    let theirs = "[keybindings]\nsearch_transcript = \"ctrl+f\"\n";
    let saved_to = path.clone();
    rho_atomic_file::meanwhile::before_next(move || std::fs::write(saved_to, theirs).unwrap());

    super::save_theme(dir.path(), "nord").unwrap_err();

    assert_eq!(std::fs::read_to_string(&path).unwrap(), theirs);
}
