use std::{collections::BTreeMap, num::NonZeroU64};

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{
        SharedCount, SharedItem, SharedLocal, SharedRecord, SharedSetup, SharedStatus, SharedWriter,
    },
    ConfigChangedParams, ConfigRevision, DaemonId, DaemonIdentity, SettingChange, SettingEntry,
    SettingKey, SettingValue, ValueSource,
};

use super::{ConfigPage, SettingsUpdate};
use crate::tui::{
    advisor_status::AdvisorStatus,
    config_row::ConfigRow,
    daemon_settings::{tests::settings, DaemonSettings, ListedModels, NamespaceValues},
    model_names::tests::with_catalog_names,
    streaming_mode::StreamingMode,
    sync_config::ConfigScope,
    sync_state::{SyncReading, SyncUpdate},
    tests::test_app,
    text_input::TextInput,
};
use crate::tui::{daemon_settings::SettingsNamespace, App, ComposerMode, UiPicker};
use rho_daemon_link::machines_sync::View;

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

    assert_eq!(app.chat.streams.mode, StreamingMode::Off);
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
const SWITCH: &str = "behavior.keep_cache_warm";
/// Of the permission mode's group.
const CLASSIFIER_REASONING: &str = "internal_agents.permission-classifier.reasoning";

/// What this machine holds of the permission mode and of a switch, each
/// beside what the machines share.
#[derive(Clone, Copy)]
struct Held {
    syncs: bool,
    /// Whether a machine shared them yet.
    shared: bool,
    mode: [&'static str; 2],
    switch: [bool; 2],
}

const SHARED: Held = Held {
    syncs: true,
    shared: true,
    mode: ["supervised"; 2],
    switch: [true; 2],
};

fn read(held: Held) -> SyncUpdate {
    let this = DaemonId::new("67e55044-10b1-426f-9247-bb680e5fe0c8").unwrap();
    let writer = SharedWriter::new(this.clone(), "generation".into());
    let item = |key: &str, [here, shared]: [SettingValue; 2]| {
        let key = SettingKey::new(key);
        let status = match (held.shared, here == shared) {
            (false, _) => SharedStatus::Separate,
            (true, true) => SharedStatus::Following,
            (true, false) => SharedStatus::Override,
        };
        let set = |value| {
            let set = SettingChange::Set {
                key: key.clone(),
                value,
            };
            let reasoning = SettingChange::Reset {
                key: SettingKey::new(CLASSIFIER_REASONING),
            };
            let along = (key.as_str() == MODE).then_some(reasoning);
            std::iter::once(set).chain(along).collect::<Vec<_>>()
        };
        let count = SharedCount::new(writer.clone(), NonZeroU64::MIN);
        let record = SharedRecord::new(key.clone(), set(shared), writer.clone(), vec![count]);
        let here = SharedLocal::new(set(here), Some("seen".into()));
        let records = Vec::from_iter(held.shared.then_some(record));
        SharedItem::new(key.clone(), Some(here), records, status)
    };
    let items = vec![
        item(MODE, held.mode.map(|mode| SettingValue::Text(mode.into()))),
        item(SWITCH, held.switch.map(SettingValue::Bool)),
    ];
    let view = View::new(
        SharedSetup::new(held.syncs.then(|| writer.clone()), items),
        rho_sessions::config::agent_schema(),
        DaemonIdentity::new(this, "workstation"),
        Ok(Vec::new()),
    );
    SyncUpdate::Read(Ok(Box::new(view)))
}

fn agent_page() -> ConfigPage {
    ConfigPage::Category {
        namespace: SettingsNamespace::Agent,
        id: "agent".into(),
    }
}

fn values_page(key: &str) -> ConfigPage {
    ConfigPage::Setting {
        namespace: SettingsNamespace::Agent,
        key: SettingKey::new(key),
    }
}

/// `/config` for all machines on a machine that holds `held`, with `page` open
/// from its row, and `row` selected there.
fn open_config(page: &ConfigPage, row: &str, held: Held) -> App {
    let mut app = test_app();
    app.config_scope = Some(ConfigScope::AllMachines);
    let no_values = || NamespaceValues {
        revision: ConfigRevision::new("1"),
        values: Default::default(),
        errors: Vec::new(),
    };
    app.daemon_settings = Some(DaemonSettings::new(
        rho_sessions::config::agent_schema(),
        Vec::new(),
        no_values(),
        no_values(),
        ListedModels::Unlisted(String::new()),
        SyncReading::Failed(String::new()),
    ));
    app.show_sync_update(read(held));
    let mut category = app.config_page_picker(&agent_page()).unwrap();
    if let ConfigPage::Setting { namespace, key } = page.clone() {
        let opened_from = ConfigRow::Setting { namespace, key }.encode();
        App::restore_picker_position(&mut category, &opened_from, String::new());
    }
    app.input_ui.set_composer(ComposerMode::Picker(category));
    if *page != agent_page() {
        app.open_config_page(page.clone());
    }
    let picker = open_picker(&mut app);
    picker.selected = (picker.items.iter())
        .position(|item| item.label == row)
        .expect("a row of the page");
    app
}

// Covers: where a change from elsewhere makes Enter do something else than the
// page showed, no row is selected, though it is still there: it takes over
// another value or shares one along, flips a switch the other way or at once,
// brings back the value it kept, or changes other machines. Typing doesn't
// select it again; moving does. Another setting's change and a person's own
// step leave their row selected, for that step alone.
// Owner: interactive TUI settings screen (pure state).
#[test]
fn enter_does_what_the_page_showed_or_nothing() {
    enum Step {
        /// This machine now holds these, by another window or machine.
        Elsewhere(Held),
        /// The same, as the person's own change.
        Own(Held),
        Tab,
        Search(&'static str),
        /// A search that hides the selected row.
        Hide(&'static str),
        Backspace,
        Down,
        Enter,
        Esc,
    }
    use Step::{Backspace, Down, Elsewhere, Enter, Esc, Hide, Own, Search, Tab};
    const SWITCH_ROW: &str = "Keep cache warm";
    const REMOVE: &str = "Remove override";
    let off = Held {
        switch: [false; 2],
        ..SHARED
    };
    let kept_mode = Held {
        mode: ["plan", "supervised"],
        ..SHARED
    };
    let kept_switch = Held {
        switch: [false, true],
        ..SHARED
    };
    let bypass = Held {
        mode: ["plan", "bypass"],
        ..SHARED
    };
    let all_bypass = Held {
        mode: ["bypass"; 2],
        ..SHARED
    };
    let stopped = Held {
        syncs: false,
        ..SHARED
    };
    let unshared = Held {
        shared: false,
        ..SHARED
    };
    let unshared_bypass = Held {
        mode: ["bypass"; 2],
        ..unshared
    };
    let alone = Held {
        syncs: false,
        ..unshared
    };
    let kept_off = Held {
        switch: [true, false],
        ..SHARED
    };
    let (mode, switch, agent) = (values_page(MODE), values_page(SWITCH), agent_page());
    let reasoning = values_page(CLASSIFIER_REASONING);
    let setup = ConfigPage::SyncSetup;
    const SHARE: &str = "Sync the other 2 settings";
    let mut found = Vec::new();
    let mut expected = Vec::new();
    for (name, page, row, before, steps, ends_on, selected) in [
        (
            "shared value",
            &mode,
            REMOVE,
            kept_mode,
            vec![Elsewhere(bypass)],
            &mode,
            None,
        ),
        (
            "page closed",
            &switch,
            REMOVE,
            kept_switch,
            vec![Elsewhere(SHARED)],
            &agent,
            None,
        ),
        (
            "flipped",
            &agent,
            SWITCH_ROW,
            SHARED,
            vec![Elsewhere(off)],
            &agent,
            None,
        ),
        (
            "no page any more",
            &agent,
            SWITCH_ROW,
            kept_switch,
            vec![Elsewhere(SHARED)],
            &agent,
            None,
        ),
        (
            "syncs",
            &agent,
            SWITCH_ROW,
            alone,
            vec![Elsewhere(SHARED)],
            &agent,
            None,
        ),
        (
            "another",
            &agent,
            SWITCH_ROW,
            SHARED,
            vec![Elsewhere(kept_mode)],
            &agent,
            Some(SWITCH_ROW),
        ),
        (
            "own flip",
            &agent,
            SWITCH_ROW,
            SHARED,
            vec![Own(off)],
            &agent,
            Some(SWITCH_ROW),
        ),
        (
            "after it",
            &agent,
            SWITCH_ROW,
            SHARED,
            vec![Own(off), Elsewhere(SHARED)],
            &agent,
            None,
        ),
        (
            "own opens a page, after it",
            &agent,
            SWITCH_ROW,
            SHARED,
            vec![Own(kept_off), Elsewhere(off)],
            &agent,
            None,
        ),
        (
            "own of a row that opens a page, after it",
            &agent,
            SWITCH_ROW,
            kept_switch,
            vec![Own(kept_off), Elsewhere(off)],
            &agent,
            None,
        ),
        (
            "own shows nothing, next step, after it",
            &agent,
            SWITCH_ROW,
            kept_switch,
            vec![Own(kept_switch), Enter, Esc, Elsewhere(SHARED)],
            &agent,
            None,
        ),
        (
            "no longer in force",
            &mode,
            "Bypass",
            all_bypass,
            vec![Elsewhere(SHARED)],
            &mode,
            None,
        ),
        (
            "no longer in force, while a search hides it",
            &mode,
            "Bypass",
            all_bypass,
            vec![
                Search("zz"),
                Elsewhere(all_bypass),
                Elsewhere(SHARED),
                Backspace,
                Backspace,
            ],
            &mode,
            None,
        ),
        (
            "found by a search that hid it",
            &agent,
            SWITCH_ROW,
            SHARED,
            vec![Hide("Override on workstation"), Elsewhere(kept_switch)],
            &agent,
            None,
        ),
        (
            "now in force",
            &mode,
            "Bypass",
            SHARED,
            vec![Elsewhere(all_bypass)],
            &mode,
            Some("Bypass"),
        ),
        (
            "for this machine too",
            &mode,
            "Bypass",
            kept_mode,
            vec![Elsewhere(SHARED)],
            &mode,
            None,
        ),
        (
            "for this machine alone",
            &mode,
            "Bypass",
            SHARED,
            vec![Elsewhere(stopped)],
            &mode,
            None,
        ),
        (
            "shares the rest",
            &setup,
            SHARE,
            unshared,
            vec![Elsewhere(unshared_bypass)],
            &setup,
            None,
        ),
        (
            "shares its group",
            &reasoning,
            "High",
            unshared,
            vec![Elsewhere(unshared_bypass)],
            &reasoning,
            None,
        ),
        (
            "shares a mode it named none of",
            &setup,
            SHARE,
            Held {
                mode: ["plan"; 2],
                ..unshared
            },
            vec![Elsewhere(Held {
                mode: ["auto"; 2],
                ..unshared
            })],
            &setup,
            None,
        ),
        (
            "only now shares",
            &reasoning,
            "High",
            Held {
                syncs: false,
                ..unshared_bypass
            },
            vec![Elsewhere(unshared_bypass)],
            &reasoning,
            None,
        ),
        (
            "found by a search again",
            &setup,
            SHARE,
            unshared,
            vec![Elsewhere(unshared_bypass), Search("Sync the"), Backspace],
            &setup,
            None,
        ),
        (
            "moved to",
            &setup,
            SHARE,
            unshared,
            vec![Elsewhere(unshared_bypass), Search("Sync the"), Down],
            &setup,
            Some(SHARE),
        ),
        (
            "same reading",
            &setup,
            SHARE,
            unshared,
            vec![Elsewhere(unshared)],
            &setup,
            Some(SHARE),
        ),
        (
            "tab",
            &agent,
            SWITCH_ROW,
            SHARED,
            vec![Tab],
            &agent,
            Some(SWITCH_ROW),
        ),
        (
            "tab closes",
            &switch,
            REMOVE,
            kept_switch,
            vec![Tab],
            &agent,
            Some(SWITCH_ROW),
        ),
    ] {
        let mut app = open_config(page, row, before);
        for step in steps {
            match step {
                // One change often refreshes the page more than once.
                Elsewhere(held) => {
                    app.show_sync_update(read(held));
                    app.refresh_open_config_page();
                }
                Own(held) => {
                    app.expect_own_change();
                    app.show_sync_update(read(held));
                    app.refresh_open_config_page();
                }
                Tab => app.switch_config_scope(),
                Search(text) => {
                    let picker = open_picker(&mut app);
                    text.chars().for_each(|ch| picker.push_filter_char(ch));
                }
                Hide(text) => {
                    open_picker(&mut app).filter = text.into();
                    assert_eq!(enter_runs(&mut app), (text.into(), None));
                }
                Backspace => open_picker(&mut app).pop_filter_char(),
                Down => open_picker(&mut app).select_next(),
                Enter => {
                    let row = open_picker(&mut app).selected_item().unwrap();
                    let value = row.value.clone();
                    app.commit_daemon_config(&value).unwrap();
                }
                Esc => assert!(app.pop_picker_level()),
            }
        }
        let picker = open_picker(&mut app);
        let runs = picker.selected_item().map(|item| item.label.clone());
        found.push((name, picker.config_page().unwrap(), runs));
        expected.push((name, ends_on.clone(), selected.map(str::to_owned)));
    }
    // A page that had no rows told of no mode.
    let mut app = open_config(&reasoning, "High", unshared_bypass);
    let empty = UiPicker::config("Classifier", Vec::new()).with_config_page(reasoning.clone());
    app.input_ui.set_composer(ComposerMode::Picker(empty));
    app.refresh_open_config_page();
    found.push(("no rows", reasoning.clone(), enter_runs(&mut app).1));
    expected.push(("no rows", reasoning.clone(), None));
    assert_eq!(found, expected);
}

// Covers: the daemon's answer to opening `/config` comes between the presses of
// a double click and the row doesn't open, though nothing on the page changed.
// Owner: interactive TUI settings screen (pure state).
#[test]
fn only_a_changed_page_forgets_the_first_press() {
    let switched = Held {
        switch: [false; 2],
        ..SHARED
    };
    for (name, answer, pairs) in [("same", SHARED, true), ("changed", switched, false)] {
        let mut app = open_config(&agent_page(), "Keep cache warm", SHARED);
        let now = std::time::Instant::now();
        let press = |app: &mut App| {
            (app.input_ui)
                .register_pointer_click(now, /*column*/ 3, /*row*/ 14, /*index*/ 0)
        };
        assert!(!press(&mut app), "{name}");
        app.show_sync_update(read(answer));
        assert_eq!(press(&mut app), pairs, "{name}");
    }
}

// Covers: Enter on what a linked machine may do here, which keeps it, doesn't
// give that back once it was lowered elsewhere.
// Owner: interactive TUI settings screen (pure state).
#[test]
fn access_lowered_elsewhere_is_not_given_back() {
    use crate::tui::machines::MachinesOutput;
    use rho_protocol::{LinkGrant, LinkedMachine, MeshListResponse, PermissionMode};
    let id = DaemonId::new("67e55044-10b1-426f-9247-bb680e5fe0c8").unwrap();
    let list = |mode| {
        let this = DaemonIdentity::new(id.clone(), "workstation");
        let lab = DaemonIdentity::new(id.clone(), "lab");
        let grant = LinkGrant::default().up_to(mode);
        let lab = LinkedMachine::new(lab, "lab", grant, /*linked_at*/ 0);
        MachinesOutput::Listed(Ok(MeshListResponse::new(this, vec![lab])))
    };
    let mut app = test_app();
    app.apply_machines(list(PermissionMode::Bypass));
    let access = ConfigPage::MachineAccess { id: id.clone() };
    let page = app.config_page_picker(&access).unwrap();
    app.input_ui.set_composer(ComposerMode::Picker(page));
    assert_eq!(enter_runs(&mut app).1.as_deref(), Some("Bypass"));
    app.apply_machines(list(PermissionMode::Plan));
    assert_eq!(enter_runs(&mut app).1, None);
}
