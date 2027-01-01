use pretty_assertions::assert_eq;
use rho_protocol::{ModelChoice, ModelOptions, ModelRef};

use rho_providers::model::favorites::CycleDirection;

use super::{model_choice, next_choice, next_pinned_model, App, PermissionMode};

// Covers: a bare id shared by two providers must not silently select the
// wrong provider; fully qualified choices work without any local catalog.
// Owner: pure daemon option selection
#[test]
fn resolve_only_unambiguous_advertised_models() {
    let first = ModelRef {
        provider: "private-host".into(),
        model: "shared".into(),
    };
    let second = ModelRef {
        provider: "other-host".into(),
        model: "shared".into(),
    };
    let options = ModelOptions {
        auth: "api-key".into(),
        current: first.clone(),
        available: vec![
            ModelChoice {
                model: first.clone(),
                label: "Private model".into(),
                reasoning: None,
            },
            ModelChoice {
                model: second.clone(),
                label: "Other model".into(),
                reasoning: None,
            },
        ],
    };
    for (reference, expected) in [
        ("private-host/shared", Some(first.clone())),
        ("Private model", Some(first)),
        ("other-host/shared", Some(second)),
        ("shared", None),
        ("openai/not-advertised", None),
    ] {
        assert_eq!(
            model_choice(&options, reference).ok(),
            expected,
            "{reference}"
        );
    }
}

// Covers: cycling uses the server's offered order, wraps, and does not invent
// a choice when the current value is unknown to this client.
// Owner: pure daemon option selection
#[test]
fn cycle_advertised_choices_without_catalog_fallbacks() {
    use rho_protocol::ReasoningLevel::{High, Low, Max, Unknown};
    for (current, available, expected) in [
        (Low, vec![Low, Max, High], Some(Max)),
        (High, vec![Low, Max, High], Some(Low)),
        (High, vec![High], Some(High)),
        (Unknown, vec![Low, High], None),
        (Low, vec![], None),
    ] {
        assert_eq!(
            next_choice(current, &available),
            expected,
            "{current:?}, {available:?}"
        );
    }
}

fn options_on(provider: &str, auth: &str) -> rho_protocol::SessionOptions {
    rho_protocol::SessionOptions {
        model: ModelOptions {
            auth: auth.into(),
            current: ModelRef {
                provider: provider.into(),
                model: "model".into(),
            },
            available: Vec::new(),
        },
        reasoning: None,
        fast_mode: None,
        permission_mode: rho_protocol::PermissionModeOptions {
            current: rho_protocol::PermissionMode::Bypass,
            available: Vec::new(),
        },
        commands: Vec::new(),
        added_dirs: Vec::new(),
    }
}

// Covers: the launch found no credentials for the config's provider, but
// the daemon session, a resumed one for instance, runs on another: it is
// not held signed out, from its first report on. One on that same provider
// and auth stays signed out.
// Owner: tui daemon session options
#[test]
fn a_session_on_another_provider_than_the_signed_out_one_is_not_signed_out() {
    for (provider, auth, signed_in) in [
        ("anthropic", "anthropic-api-key", true),
        ("openai", "chatgpt", true),
        ("openai", "api-key", false),
    ] {
        let mut app = crate::tui::tests::test_app();
        app.info.runtime.provider = "openai".into();
        app.info.runtime.auth = "api-key".into();
        app.info.services.auth_unavailable = Some("no credentials for openai".into());

        app.show_daemon_options(options_on(provider, auth));

        assert_eq!(app.setup_state().signed_in, signed_in, "{provider} {auth}");
    }
}

// Covers: a daemon session's first launch opens at sign-in when it is
// signed out and no other auth offers a model. The daemon always lists the
// session's own model, so a list of one is nothing to choose from.
// Owner: tui daemon session options
#[test]
fn a_signed_out_first_launch_has_a_model_to_choose_only_from_another_auth() {
    let choice = |provider: &str| ModelChoice {
        model: ModelRef {
            provider: provider.into(),
            model: "model".into(),
        },
        label: provider.into(),
        reasoning: None,
    };
    for (signed_out, available, can_choose) in [
        (true, vec![choice("openai")], false),
        (true, vec![choice("openai"), choice("anthropic")], true),
        (false, vec![choice("openai")], true),
    ] {
        let mut app = crate::tui::tests::test_app();
        let mut options = options_on("openai", "api-key");
        options.model.available = available;
        app.info.runtime.provider = "openai".into();
        app.info.runtime.auth = "api-key".into();
        app.show_daemon_options(options);
        app.info.services.auth_unavailable = signed_out.then(|| "no credentials".into());

        assert_eq!(app.daemon_setup_can_choose_model(), can_choose);
    }
}

// Covers: a daemon session's model picker lists the models the daemon
// offers under the TUI's own pins and scope, and a picker opened mid-turn
// marks the model already asked for.
// Owner: tui daemon session options
#[test]
fn the_model_picker_lays_offered_models_out_by_pin_and_pending_switch() {
    let choice = |provider: &str, model: &str| ModelChoice {
        model: ModelRef {
            provider: provider.into(),
            model: model.into(),
        },
        label: model.to_uppercase(),
        reasoning: None,
    };
    let rows = |app: &crate::tui::App| {
        let picker = app.daemon_model_picker().expect("daemon options are shown");
        let rows: Vec<_> = picker
            .items
            .iter()
            .map(|item| {
                let badge = item.badge.as_ref().map(|badge| badge.text.clone());
                (item.value.clone(), badge)
            })
            .collect();
        (picker.title.clone(), rows)
    };
    let row = |value: &str, badge: Option<&str>| (value.to_owned(), badge.map(str::to_owned));
    let mut app = crate::tui::tests::test_app();
    let mut options = options_on("openai", "api-key");
    options.model.available = vec![
        choice("openai", "model"),
        choice("xai", "grok"),
        choice("poolside", "laguna"),
    ];
    app.show_daemon_options(options);

    assert_eq!(
        rows(&app),
        (
            "select model · all".to_owned(),
            vec![
                row("openai/model", Some("selected")),
                row("xai/grok", None),
                row("poolside/laguna", None),
            ]
        ),
        "no pins"
    );

    app.info.runtime.favorite_models = vec!["xai/grok".into(), "not/offered".into()];
    assert_eq!(
        rows(&app),
        (
            "select model · pinned".to_owned(),
            vec![row("xai/grok", Some("pinned"))]
        ),
        "a pin the daemon offers"
    );

    app.begin_provider_turn_ui();
    app.daemon_option_requests
        .push_back(rho_protocol::SessionChange::Model {
            model: ModelRef {
                provider: "xai".into(),
                model: "grok".into(),
            },
            auth: None,
            setup: false,
        });
    assert_eq!(
        rows(&app),
        (
            "select model for next turn · pinned".to_owned(),
            vec![row("xai/grok", Some("pinned, pending"))]
        ),
        "a switch queued behind the turn"
    );
}

// Covers: a session on an alias (Mistral's default `mistral-medium-latest`)
// gets the alias in its listed model's row from the daemon: the picker opens
// on that row, marked selected and pinned by a pin of the listed id; pin
// cycling moves on from that pin; and `/model` with the
// listed id names the current model rather than refusing it (#1945).
// Owner: tui daemon session options
#[test]
fn a_current_alias_is_the_row_offered_in_its_listed_models_place() {
    use rho_providers::model::provider_models::{
        replace_cached_aliased_provider_models_for_tests, with_provider_models_cache_dir_for_tests,
    };

    let model = |provider: &str, model: &str| ModelRef {
        provider: provider.into(),
        model: model.into(),
    };
    let alias = model("mistral", "mistral-small-latest");
    let cache = tempfile::tempdir().unwrap();
    let (picker, by_listed_id, cycled) =
        with_provider_models_cache_dir_for_tests(cache.path().to_path_buf(), || {
            replace_cached_aliased_provider_models_for_tests(
                "mistral",
                &[(
                    "mistral-small-2603",
                    "Mistral Small 4",
                    &["mistral-small-latest"],
                )],
            )
            .unwrap();
            let mut app = crate::tui::tests::test_app();
            app.info.runtime.favorite_models = vec![
                "xai/grok".into(),
                "mistral/mistral-small-2603".into(),
                "poolside/laguna".into(),
            ];
            let mut options = options_on("mistral", "api-key");
            options.model.current = alias.clone();
            options.model.available = [
                model("xai", "grok"),
                alias.clone(),
                model("poolside", "laguna"),
            ]
            .map(|model| ModelChoice {
                label: model.model.clone(),
                model,
                reasoning: None,
            })
            .to_vec();
            app.show_daemon_options(options);
            let picker = app.daemon_model_picker().expect("daemon options are shown");
            let by_listed_id = model_choice(
                &app.daemon_options.as_ref().unwrap().model,
                "mistral/mistral-small-2603",
            )
            .ok();
            let options = &app.daemon_options.as_ref().unwrap().model;
            let favorites = rho_providers::model::favorites::normalized_favorite_models(
                &app.info.runtime.favorite_models,
            );
            let cycled = next_pinned_model(
                &options.available,
                &favorites,
                &options.current,
                CycleDirection::Forward,
            )
            .cloned();
            (picker, by_listed_id, cycled)
        });

    let rows: Vec<_> = picker
        .items
        .iter()
        .map(|item| {
            let badge = item.badge.as_ref().map(|badge| badge.text.as_str());
            (item.value.as_str(), badge)
        })
        .collect();
    assert_eq!(
        (rows, picker.selected),
        (
            vec![
                ("xai/grok", Some("pinned")),
                ("mistral/mistral-small-latest", Some("pinned, selected")),
                ("poolside/laguna", Some("pinned")),
            ],
            1
        )
    );
    assert_eq!(by_listed_id, Some(alias));
    assert_eq!(cycled, Some(model("poolside", "laguna")));
}

/// Who asked for the model switch whose options arrive.
#[derive(Clone, Copy)]
enum Switch {
    /// `/login`, after storing credentials.
    Login,
    /// The person, with `/model`.
    Model,
    /// The person, after the daemon refused the same switch from `/login`.
    ModelAfterRefusedLogin,
    /// `/login`, whose request finished before the options showed it.
    LoginFinishedFirst,
}

// Covers: a model switch this TUI asked for says where it landed, except
// the one `/login` sent after storing credentials: its status line already
// names the model and the credentials, and stays, whichever of its request
// and its options the TUI sees first. A login switch the daemon refused
// quiets nothing later (#1818, #1880).
// Owner: tui daemon session options
#[test]
fn a_switch_login_asked_for_keeps_logins_status_line() {
    const LOGIN: &str = "stored credentials for anthropic and selected anthropic/model";
    let kept: Vec<_> = [
        Switch::Login,
        Switch::Model,
        Switch::ModelAfterRefusedLogin,
        Switch::LoginFinishedFirst,
    ]
    .into_iter()
    .map(|switch| {
        let mut app = crate::tui::tests::test_app();
        app.show_daemon_options(options_on("openai", "api-key"));
        let switched = options_on("anthropic", "anthropic-api-key");
        let model = switched.model.current.clone();
        let change = rho_protocol::SessionChange::Model {
            model: model.clone(),
            auth: None,
            setup: false,
        };
        app.daemon_option_requests.push_back(change.clone());
        match switch {
            Switch::Login => app.daemon_option_requests.named_by_login(),
            Switch::Model => {}
            Switch::ModelAfterRefusedLogin => {
                app.daemon_option_requests.named_by_login();
                app.finish_daemon_option_request(/*refused*/ true);
                app.daemon_option_requests.push_back(change);
            }
            Switch::LoginFinishedFirst => {
                app.daemon_option_requests.named_by_login();
                app.finish_daemon_option_request(/*refused*/ false);
            }
        }
        app.set_status(LOGIN);

        app.show_daemon_options(switched);
        if !matches!(switch, Switch::LoginFinishedFirst) {
            app.finish_daemon_option_request(/*refused*/ false);
        }

        app.last_status == LOGIN
    })
    .collect();

    assert_eq!(kept, vec![true, false, false, true]);
}

// Covers: a switch notice promises `/new` can carry the pick. Neither a
// pending request nor a lone options event makes that promise (#1880).
// Owner: TUI daemon option ordering; a PTY cannot order the two routes.
#[test]
fn a_switch_says_where_it_landed_whenever_its_request_finished() {
    use Step::*;
    #[derive(Clone, Copy, Debug)]
    enum Step {
        AskAgain,
        AskOther,
        PermissionUpdate,
        Applied,
        Refused,
        Target,
        Other,
    }

    const BEFORE: &str = "status before the switch";
    for (steps, announce_at) in [
        (&[Target, Applied][..], Some(1)),
        (
            &[
                AskOther, AskAgain, Target, Other, Target, Applied, Applied, Applied,
            ],
            Some(7),
        ),
        (
            &[
                AskOther, AskAgain, Applied, Applied, Target, Other, Target, Applied,
            ],
            Some(7),
        ),
        (
            &[AskAgain, Target, Other, Applied, Target, Applied],
            Some(5),
        ),
        (
            &[
                AskOther, AskAgain, Applied, Applied, Target, Other, Applied, Target,
            ],
            Some(7),
        ),
        (
            &[AskAgain, Target, Other, Target, Applied, Applied],
            Some(5),
        ),
        (&[AskOther, Applied, Target, Refused], Some(3)),
        (
            &[AskOther, Applied, AskAgain, Target, Refused, Applied],
            Some(5),
        ),
        (
            &[AskOther, Applied, AskAgain, Target, Refused, Refused],
            Some(5),
        ),
        (
            &[AskAgain, AskOther, Target, Applied, Applied, Refused],
            Some(5),
        ),
        (&[AskOther, Target, Applied, Refused], Some(3)),
        (&[AskOther, Applied, Target, Other, Refused], None),
        (&[AskAgain, Target, Refused, Applied], Some(3)),
        (&[AskAgain, Applied, Refused, Target], Some(3)),
        (&[AskAgain, Target, Applied, Applied], Some(3)),
        (&[AskAgain, Target, Refused, Refused], None),
        (&[Applied, Target], Some(1)),
        (&[Applied, PermissionUpdate, Target], Some(2)),
        (&[Refused, Other], None),
        (&[Refused, Target], None),
        (&[Target, Refused], None),
        (&[Applied, Other, Target], None),
        (&[Target, Other, Applied, Target], None),
    ] {
        let mut app = crate::tui::tests::test_app();
        app.show_daemon_options(options_on("openai", "api-key"));
        let asked = options_on("anthropic", "anthropic-api-key");
        let change = rho_protocol::SessionChange::Model {
            model: asked.model.current.clone(),
            auth: None,
            setup: false,
        };
        app.daemon_option_requests.push_back(change.clone());
        for (index, step) in steps.iter().enumerate() {
            app.set_status(BEFORE);
            match step {
                AskAgain => app.daemon_option_requests.push_back(change.clone()),
                AskOther => {
                    app.daemon_option_requests
                        .push_back(rho_protocol::SessionChange::Model {
                            model: options_on("xai", "api-key").model.current,
                            auth: None,
                            setup: false,
                        })
                }
                PermissionUpdate => {
                    let mut options = options_on("openai", "api-key");
                    options.permission_mode.current = rho_protocol::PermissionMode::Plan;
                    app.show_daemon_options(options);
                }
                Applied => app.finish_daemon_option_request(/*refused*/ false),
                Refused => app.finish_daemon_option_request(/*refused*/ true),
                Target => app.show_daemon_options(asked.clone()),
                Other => app.show_daemon_options(options_on("xai", "api-key")),
            }
            assert_eq!(
                app.last_status != BEFORE,
                announce_at == Some(index),
                "{steps:?} after step {index}"
            );
        }
    }
}

/// An app on Rho's own loop in `current`, with no classifier read yet, and
/// the path of its config.
fn app_in(current: rho_protocol::PermissionMode) -> (App, std::path::PathBuf) {
    use rho_protocol::PermissionMode::{AllowEdits, Auto, Bypass, Plan, Supervised};
    let mut app = crate::tui::tests::test_app();
    app.info.runtime.internal_agents.clear();
    let path = app
        .info
        .services
        .config_repository
        .configured_path()
        .unwrap();
    let mut options = options_on("openai", "api-key");
    options.permission_mode = rho_protocol::PermissionModeOptions {
        current,
        available: vec![Plan, Supervised, AllowEdits, Auto, Bypass],
    };
    app.daemon_options = Some(options);
    (app, path)
}

// Covers: persistent reasoning that another window turned off isn't turned on
// by the Enter of a person whose `/config` still showed it on. Their own flip
// keeps the row selected, one the daemon refused doesn't.
// Owner: tui daemon session options
#[test]
fn a_session_switch_flipped_elsewhere_is_not_flipped_back() {
    use crate::tui::{config_row::ConfigRow, settings_screen::ConfigPage, ComposerMode};
    // What the person asks for, whether the first is refused, what shows then.
    for (own, refused, shows, stays) in [
        (vec![], false, vec![false], false),
        (vec![false], false, vec![false], true),
        (vec![false], true, vec![false], false),
        (vec![false, true], false, vec![false, true], true),
        (vec![false], false, vec![false, true], false),
        (vec![false, true], false, vec![false, true, false], false),
    ] {
        let (mut app, _) = app_in(rho_protocol::PermissionMode::Supervised);
        app.persistent_reasoning = Some(true);
        let mut page = app.config_page_picker(&ConfigPage::Root).unwrap();
        let row = ConfigRow::SessionPersistentReasoning.encode();
        App::restore_picker_position(&mut page, &row, String::new());
        app.input_ui.set_composer(ComposerMode::Picker(page));
        for &enabled in &own {
            let change = rho_protocol::SessionChange::PersistentReasoning { enabled };
            app.daemon_option_requests.push_back(change);
            app.expect_own_change();
        }
        if refused {
            app.finish_daemon_option_request(/*refused*/ true);
        }
        // Both may show before the first request is known to be done.
        for &enabled in &shows {
            app.show_persistent_reasoning(Some(enabled));
        }
        let ComposerMode::Picker(page) = app.input_ui.composer() else {
            panic!("the page stays open");
        };
        let selected = page.selected_item().map(|item| item.value.as_str());
        let case = (own, refused, shows);
        assert_eq!(selected, stays.then_some(row.as_str()), "{case:?}");
    }
}

// Covers: a config that does not parse cannot say whether Auto comes next:
// cycling stops there with its error, and nowhere else, the picker still
// offers the session's modes, and picking Auto shows the same error rather
// than ask for a classifier the file may name.
// Owner: tui daemon session options
#[test]
fn cycling_the_mode_never_skips_auto_for_a_config_not_read() {
    use rho_protocol::PermissionMode::{AllowEdits, Supervised};
    for (current, next) in [
        (AllowEdits, Err(())),
        (Supervised, Ok(Some(PermissionMode::AllowEdits))),
    ] {
        let (mut app, path) = app_in(current);
        std::fs::write(&path, "[behav").unwrap();
        rho_sessions::settled_file::clock::set_now(
            std::time::SystemTime::now() + std::time::Duration::from_secs(3600),
        );
        assert_eq!(
            app.next_permission_mode()
                .map(|choice| choice.map(|choice| choice.mode))
                .map_err(|_| ()),
            next,
            "from {current:?}"
        );
        assert!(app.daemon_permission_picker().is_some());
        app.set_daemon_permission(PermissionMode::Auto).unwrap();
        assert!(matches!(
            app.history.last(),
            Some(crate::tui::Entry::Error(_))
        ));
        assert!(matches!(
            app.input_ui.composer(),
            crate::tui::ComposerMode::Input
        ));
    }
}

// Covers: presses that need the classifier during a save never wait, so none
// queue up to move several modes at once, nor move a mode; each says why.
// Once the save is done, a press goes to Auto, whose classifier the file
// names. Leaving Auto needs no classifier and records the finished save.
// Owner: tui daemon session options
#[test]
fn only_a_press_that_needs_the_classifier_is_refused_during_a_save() {
    use rho_sessions::settled_file::clock;
    const SAVED: &str = "[internal_agents.permission-classifier]\nprovider = \"xai\"\nmodel = \"judge\"\nauth = \"xai-oauth\"\n";
    let (mut app, path) = app_in(rho_protocol::PermissionMode::AllowEdits);
    std::fs::write(&path, "").unwrap();
    clock::on_pause(|_| panic!("a press waits"));

    for _ in 0..2 {
        app.history.set_entries(Vec::new());
        app.cycle_daemon_permission().unwrap();
        assert!(matches!(
            app.history.last(),
            Some(crate::tui::Entry::Error(_))
        ));
        assert!(app.daemon_option_requests.iter().next().is_none());
    }

    app.daemon_options.as_mut().unwrap().permission_mode.current =
        rho_protocol::PermissionMode::Auto;
    let saving = path.clone();
    let mut finished = false;
    clock::on_pause(move |_| {
        if !std::mem::replace(&mut finished, true) {
            std::fs::write(&saving, "[behavior]\npermission_mode = \"plan\"\n").unwrap();
        }
    });
    let choice = app.next_permission_mode().unwrap().unwrap();
    assert_eq!(
        (choice.mode, choice.made_on.permission_mode),
        (PermissionMode::Bypass, PermissionMode::Plan)
    );
    app.daemon_options.as_mut().unwrap().permission_mode.current =
        rho_protocol::PermissionMode::AllowEdits;
    std::fs::write(&path, SAVED).unwrap();
    clock::set_now(std::time::SystemTime::now() + std::time::Duration::from_secs(3600));
    assert_eq!(
        app.next_permission_mode()
            .unwrap()
            .map(|choice| choice.mode),
        Some(PermissionMode::Auto)
    );
}

// Covers: a refresh waits for one save, even if the file never settles.
// Owner: permission picker refresh under the controlled settings clock
#[test]
fn refreshing_the_permission_page_waits_only_once() {
    use rho_sessions::settled_file::clock;
    use std::{cell::Cell, rc::Rc};
    let (mut app, path) = app_in(rho_protocol::PermissionMode::AllowEdits);
    app.open_daemon_permission_picker();
    let pauses = Rc::new(Cell::new(0));
    let count = Rc::clone(&pauses);
    std::fs::write(&path, "").unwrap();
    clock::on_pause(move |_| {
        count.set(count.get() + 1);
        std::fs::write(&path, format!("# {}\n", count.get())).unwrap();
    });
    app.daemon_permission_picker().unwrap();
    let alone = pauses.replace(0);
    app.refresh_open_config_page();
    assert_eq!(pauses.get(), alone);
}
