use std::collections::BTreeMap;

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{SharedItem, SharedLocal, SharedSetup, SharedStatus, SharedWriter},
    ConfigChangedParams, ConfigRevision, DaemonId, DaemonIdentity, SettingChange, SettingEntry,
    SettingKey, SettingValue, ValueSource,
};

use super::{ConfigPage, SettingsUpdate};
use crate::app::machines_sync::View;
use crate::tui::{
    advisor_status::AdvisorStatus,
    daemon_settings::{tests::settings, DaemonSettings, ListedModels, NamespaceValues},
    model_names::tests::with_catalog_names,
    streaming_mode::StreamingMode,
    sync_config::ConfigScope,
    sync_state::SyncUpdate,
    tests::test_app,
    text_input::TextInput,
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

const MODE: &str = "behavior.permission_mode";
/// Shared together with the permission mode.
const CLASSIFIER_REASONING: &str = "internal_agents.permission-classifier.reasoning";

/// What a machine in `mode` tells of its settings, which no machine shared yet.
fn unshared(mode: &str, syncs: bool) -> SyncUpdate {
    let this = DaemonId::new("67e55044-10b1-426f-9247-bb680e5fe0c8").unwrap();
    let writer = syncs.then(|| SharedWriter::new(this.clone(), "generation".into()));
    let value = vec![
        SettingChange::Set {
            key: SettingKey::new(MODE),
            value: SettingValue::Text(mode.into()),
        },
        SettingChange::Reset {
            key: SettingKey::new(CLASSIFIER_REASONING),
        },
    ];
    let here = SharedLocal::new(value, Some(mode.into()));
    let item = SharedItem::new(
        SettingKey::new(MODE),
        Some(here),
        Vec::new(),
        SharedStatus::Separate,
    );
    let view = View::new(
        SharedSetup::new(writer, vec![item]),
        crate::config::agent_schema(),
        DaemonIdentity::new(this, "workstation"),
        Ok(Vec::new()),
    );
    SyncUpdate::Read(Ok(Box::new(view)))
}

/// `page` of `/config`, for all machines once this one syncs.
fn open_for_all_machines(page: &ConfigPage, reading: SyncUpdate) -> App {
    let mut app = test_app();
    app.config_scope = Some(ConfigScope::AllMachines);
    let no_values = || NamespaceValues {
        revision: ConfigRevision::new("1"),
        values: Default::default(),
        errors: Vec::new(),
    };
    app.daemon_settings = Some(DaemonSettings::new(
        crate::config::agent_schema(),
        Vec::new(),
        no_values(),
        no_values(),
        ListedModels::Unlisted(String::new()),
    ));
    app.show_sync_update(reading);
    let page = app.config_page_picker(page).unwrap();
    app.input_ui.set_composer(ComposerMode::Picker(page));
    app
}

// Covers: a change from elsewhere deselects a row that shares this machine's
// permission mode along, when the row now names another mode or only now
// shares. An unchanged reading and the person's own Tab keep it selected.
// Owner: interactive TUI settings screen (pure state).
#[test]
fn enter_shares_no_mode_the_row_did_not_show() {
    let rest = (ConfigPage::SyncSetup, "Sync the other 1 setting");
    let reasoning = ConfigPage::Setting {
        namespace: SettingsNamespace::Agent,
        key: SettingKey::new(CLASSIFIER_REASONING),
    };
    let along = (reasoning, "High");
    let syncs = |mode| unshared(mode, /*syncs*/ true);
    let mut found = Vec::new();
    let mut expected = Vec::new();
    for ((page, row), before, after, kept) in [
        (&rest, syncs("plan"), Some(syncs("auto")), false),
        (&rest, syncs("supervised"), Some(syncs("supervised")), true),
        (&along, syncs("supervised"), Some(syncs("bypass")), false),
        (&along, syncs("plan"), Some(syncs("auto")), false),
        (
            &along,
            unshared("bypass", /*syncs*/ false),
            Some(syncs("bypass")),
            false,
        ),
        // Tab to this machine only, and back.
        (&along, syncs("bypass"), None, true),
    ] {
        let mut app = open_for_all_machines(page, before);
        let picker = open_picker(&mut app);
        picker.selected = (picker.items.iter())
            .position(|item| item.label == *row)
            .expect("a row of the page");
        match after {
            Some(reading) => {
                app.show_sync_update(reading);
                // One change often refreshes the page more than once.
                app.refresh_open_config_page();
            }
            None => {
                app.switch_config_scope();
                app.switch_config_scope();
            }
        }
        found.push(enter_runs(&mut app).1);
        expected.push(kept.then(|| row.to_string()));
    }
    // A page that had no rows told of no mode.
    let (page, _) = along;
    let mut app = open_for_all_machines(&page, syncs("bypass"));
    let empty = UiPicker::config("Classifier", Vec::new()).with_config_page(page);
    app.input_ui.set_composer(ComposerMode::Picker(empty));
    app.refresh_open_config_page();
    found.push(enter_runs(&mut app).1);
    expected.push(None);
    assert_eq!(found, expected);
}
