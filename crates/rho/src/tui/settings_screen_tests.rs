use std::collections::BTreeMap;

use pretty_assertions::assert_eq;
use rho_protocol::{
    ConfigChangedParams, ConfigRevision, SettingEntry, SettingKey, SettingValue, ValueSource,
};

use super::{ConfigPage, SettingsUpdate};
use crate::tui::{
    advisor_status::AdvisorStatus, daemon_settings::tests::settings,
    model_names::tests::with_catalog_names, streaming_mode::StreamingMode,
    sync_config::ConfigScope, tests::test_app, text_input::TextInput,
};
use crate::tui::{daemon_settings::SettingsNamespace, App, ComposerMode, UiPicker};

// Covers: once the daemon's settings are read, every advisor surface shows
// them, not the config the TUI started with, which `/advisor` and `/config`
// never change.
// Owner: interactive TUI settings screen (pure state).
#[test]
fn advisor_surfaces_follow_the_daemon_settings() {
    let mut app = test_app();
    let before = app.advisor_status();
    app.show_daemon_settings(SettingsUpdate::Loaded(Box::new(settings())));

    assert_eq!(
        (
            before,
            with_catalog_names(&[("openai", "gpt-5.5", "GPT-5.5")], || app.advisor_status())
        ),
        (
            AdvisorStatus::Off,
            AdvisorStatus::Reviewing {
                model: "GPT-5.5".into()
            }
        )
    );
}

// Covers: the streaming shortcut's unsaved mode survives reading the saved
// settings again, as after a daemon restart, instead of reverting to the
// saved one.
// Owner: interactive TUI settings screen (pure state).
#[test]
fn reading_the_settings_again_keeps_the_shortcuts_streaming_mode() {
    let mut app = test_app();
    app.set_streaming_mode(StreamingMode::Off);
    app.show_daemon_settings(SettingsUpdate::Loaded(Box::new(settings())));

    assert_eq!(app.streams.mode, StreamingMode::Off);
}

// Covers: a settings read that fails, as after a daemon restart, drops the
// settings read before, whose revision the restarted daemon no longer
// tracks and whose changes no longer arrive, instead of showing them stale.
// Owner: interactive TUI settings screen (pure state).
#[test]
fn a_failed_settings_read_drops_the_earlier_settings() {
    let mut app = test_app();
    app.show_daemon_settings(SettingsUpdate::Loaded(Box::new(settings())));
    app.show_daemon_settings(SettingsUpdate::Unreadable("connection lost".into()));

    assert_eq!(app.advisor_status(), AdvisorStatus::Off);
}

// Covers: a settings read that fails while `/config` shows one of their
// pages leaves that page, whose rows no longer save, rather than showing it
// stale.
// Owner: interactive TUI settings screen (pure state).
#[test]
fn a_failed_settings_read_leaves_an_open_settings_page() {
    let mut app = test_app();
    app.show_daemon_settings(SettingsUpdate::Loaded(Box::new(settings())));
    let category = app
        .config_page_picker(&ConfigPage::Category {
            namespace: SettingsNamespace::Agent,
            id: "context".into(),
        })
        .expect("a category of the settings read");
    app.input_ui.set_composer(ComposerMode::Picker(category));
    let page = |app: &crate::tui::App| match app.input_ui.composer() {
        ComposerMode::Picker(picker) => picker.config_page(),
        _ => None,
    };
    let before = page(&app);
    app.show_daemon_settings(SettingsUpdate::Unreadable("connection lost".into()));

    assert_eq!(
        (before, page(&app)),
        (
            Some(ConfigPage::Category {
                namespace: SettingsNamespace::Agent,
                id: "context".into(),
            }),
            None
        )
    );
}

// Covers: a number typed for all machines isn't saved once this machine no
// longer syncs, where it would go to this machine's file alone. The page says
// so.
// Owner: interactive TUI settings screen (pure state).
#[test]
fn a_change_typed_for_other_machines_than_it_would_reach_is_not_saved() {
    let mut app = test_app();
    app.show_daemon_settings(SettingsUpdate::Loaded(Box::new(settings())));
    let category = app
        .config_page_picker(&ConfigPage::Category {
            namespace: SettingsNamespace::Agent,
            id: "context".into(),
        })
        .expect("a category of the settings read");
    let key = SettingKey::new("compaction.compact_threshold_percent");
    let input = TextInput::setting(
        SettingsNamespace::Agent,
        key.clone(),
        Some(ConfigScope::AllMachines),
        "compact threshold on all machines".into(),
        "60".into(),
    );
    app.input_ui
        .set_composer(ComposerMode::TextInput(input.with_return_picker(category)));
    // A save would panic, as no session takes it.
    app.commit_setting_input(
        SettingsNamespace::Agent,
        key,
        Some(ConfigScope::AllMachines),
        "60",
    );

    let ComposerMode::Picker(page) = app.input_ui.composer() else {
        panic!("the page the editor opened over");
    };
    assert!(page.shows_error());
}

/// Has the daemon hold `value` of the inline shell, a choice of two.
fn hold_shell(app: &mut App, value: &str, source: ValueSource) {
    let mut settings = settings();
    settings.apply(ConfigChangedParams {
        namespace: SettingsNamespace::Agent.wire(),
        revision: ConfigRevision::new("a2"),
        values: BTreeMap::from([(
            SettingKey::new("behavior.inline_shell"),
            SettingEntry {
                value: Some(SettingValue::Text(value.into())),
                source,
            },
        )]),
        errors: Vec::new(),
    });
    app.show_daemon_settings(SettingsUpdate::Loaded(Box::new(settings)));
}

fn open_picker(app: &mut App) -> &mut UiPicker {
    match app.input_ui.composer_mut() {
        ComposerMode::Picker(picker) => picker,
        _ => panic!("a page stays open"),
    }
}

/// The search of the open page, and the row Enter runs.
fn enter_runs(app: &mut App) -> (String, Option<String>) {
    let picker = open_picker(app);
    let row = picker.selected_item().map(|item| item.label.clone());
    (picker.filter.clone(), row)
}

// Covers: a change from elsewhere leaves Enter, Space and clicks no row the
// person didn't choose: a search without a match stays, and where the row
// they were on is gone, none is selected, also after a Space, until they
// move.
// Owner: interactive TUI settings screen (pure state).
#[test]
fn a_change_from_elsewhere_selects_no_other_row() {
    let shell = ConfigPage::Setting {
        namespace: SettingsNamespace::Agent,
        key: SettingKey::new("behavior.inline_shell"),
    };
    let mut app = test_app();
    hold_shell(&mut app, "zsh", ValueSource::Global);
    let mut page = app.config_page_picker(&shell).unwrap();
    page.filter = "zz".into();
    app.input_ui.set_composer(ComposerMode::Picker(page));
    hold_shell(&mut app, "bash", ValueSource::Global);
    assert_eq!(enter_runs(&mut app), ("zz".into(), None));

    // `s` matches every row.
    for search in ["", "s"] {
        hold_shell(&mut app, "bash", ValueSource::Global);
        let mut page = app.config_page_picker(&shell).unwrap();
        page.filter = search.into();
        // The row that resets the setting, which goes once it is reset.
        page.select_last_match();
        app.input_ui.set_composer(ComposerMode::Picker(page));
        hold_shell(&mut app, "bash", ValueSource::Default);
        assert_eq!(enter_runs(&mut app), (search.into(), None));
        open_picker(&mut app).push_filter_char(' ');
        let search = format!("{search} ");
        assert_eq!(enter_runs(&mut app), (search.clone(), None));
        open_picker(&mut app).select_next();
        assert_eq!(enter_runs(&mut app), (search, Some("Bash".into())));
    }

    // A page still waiting for its rows opens on one of them.
    let waiting = UiPicker::config("Inline shell", Vec::new()).with_config_page(shell);
    app.input_ui.set_composer(ComposerMode::Picker(waiting));
    app.refresh_open_config_page();
    assert_eq!(enter_runs(&mut app), (String::new(), Some("Bash".into())));
}
