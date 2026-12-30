use pretty_assertions::assert_eq;
use rho_protocol as wire;

use std::sync::Arc;

use super::{DraftOptions, LaunchFlag, SettingOrigin, SettingOrigins};
use crate::{
    config::agent_keys::PERMISSION_CLASSIFIER_AGENT_ID,
    config::{AuthOrigin, Config, InternalAgentModelConfig},
};
use rho_other_agents::permission::PermissionMode;

fn draft(provider: &str, model: &str, auth: &str) -> DraftOptions {
    let config = Config::with_model(provider, model, auth);
    DraftOptions::new(
        config,
        vec!["xai-oauth".into(), "codex".into()],
        Vec::new(),
        Vec::new(),
    )
}

// Covers: a setting chosen before the session opens moves the options the
// TUI shows the way the daemon's would, and a session that replaces this
// one carries the ones chosen.
// Owner: session options
#[test]
fn applied_settings_show_in_the_options_and_carry() {
    let mut draft = draft("openai-codex", "gpt-5.5", "codex");
    let file = Arc::new(Config::default());
    let changes = [
        wire::SessionChange::Model {
            model: wire::ModelRef {
                provider: "xai".into(),
                model: "grok-4.7".into(),
            },
            auth: None,
            setup: false,
        },
        wire::SessionChange::FastMode { enabled: true },
        wire::SessionChange::PermissionMode {
            mode: wire::PermissionMode::Supervised,
        },
    ];
    for change in changes {
        match &change {
            wire::SessionChange::Model { model, .. } => draft.set_model(model, None),
            wire::SessionChange::FastMode { enabled } => draft.set_fast_mode(*enabled),
            wire::SessionChange::PermissionMode { mode } => draft.set_permission_mode(*mode, &file),
            _ => unreachable!("only settings above"),
        }
        .expect("the draft takes the setting");
        draft.chose(&change, Arc::clone(&file));
    }
    let options = draft.options();

    assert_eq!(
        (
            &options.model.current,
            options.model.auth.as_str(),
            options.fast_mode.clone(),
            options.permission_mode.current,
        ),
        (
            &wire::ModelRef {
                provider: "xai".into(),
                model: "grok-4.7".into(),
            },
            "xai-oauth",
            Some(wire::FastModeOptions { enabled: true }),
            wire::PermissionMode::Supervised,
        )
    );
    let mut carried = DraftOptions::new(
        Config::default(),
        vec!["xai-oauth".into(), "codex".into()],
        options.commands.clone(),
        Vec::new(),
    );
    carried.carry(&options, draft.origins());
    assert_eq!(carried.options(), options);
}

// Covers: a session not opened yet shows the config saved since for what
// nobody chose, and keeps what someone did, as the session opens.
// Owner: session options
#[test]
fn a_draft_follows_config_but_for_what_was_chosen() {
    let mut draft = draft("openai-codex", "gpt-5.5", "codex");
    let choice = wire::SessionChange::PermissionMode {
        mode: wire::PermissionMode::Plan,
    };
    draft
        .set_permission_mode(wire::PermissionMode::Plan, &Config::default())
        .unwrap();
    draft.chose(&choice, Arc::new(Config::default()));

    let mut saved = Config::with_model("xai", "grok-4.7", "xai-oauth");
    saved.permission_mode = PermissionMode::Supervised;
    draft.follow_config(saved);

    let options = draft.options();
    assert_eq!(
        (
            options.model.current.model.as_str(),
            options.permission_mode.current,
            draft.origins().of(&choice),
            draft.picked_model(),
        ),
        (
            "grok-4.7",
            wire::PermissionMode::Plan,
            SettingOrigin::Chosen,
            None,
        )
    );
}

// Covers: a config change never drops a choice the draft could not make
// again: Auto once the classifier model is gone, which would leave the
// session on the config's Bypass, and fast mode on a model without it. An
// Auto carried from another session, which the daemon drops then, shows as
// the config's mode at once.
// Owner: session options
#[test]
fn a_draft_keeps_choices_the_new_config_would_refuse() {
    let mut draft = draft("xai", "grok-4.7", "xai-oauth");
    let file = Arc::new(Config::default());
    let mut classifier = Config::default();
    classifier.internal_agents.insert(
        PERMISSION_CLASSIFIER_AGENT_ID.into(),
        InternalAgentModelConfig::new("openai-codex".into(), "gpt-5.5".into(), "codex".into()),
    );
    let auto = wire::SessionChange::PermissionMode {
        mode: wire::PermissionMode::Auto,
    };
    let fast = wire::SessionChange::FastMode { enabled: true };
    draft
        .set_permission_mode(wire::PermissionMode::Auto, &classifier)
        .unwrap();
    draft.chose(&auto, Arc::clone(&file));
    draft.set_fast_mode(true).unwrap();
    draft.chose(&fast, file);

    let mut without = Config::with_model("xai", "grok-4.5", "xai-oauth");
    without.permission_mode = PermissionMode::Bypass;
    let mut carried = DraftOptions::new(classifier, Vec::new(), Vec::new(), Vec::new());
    carried.carry(&draft.options(), draft.origins());
    let carried_mode = carried.options().permission_mode.current;
    carried.follow_config(without.clone());
    assert_eq!(
        (carried_mode, carried.options().permission_mode.current),
        (wire::PermissionMode::Auto, wire::PermissionMode::Bypass)
    );
    draft.follow_config(without);
    let mode = draft.options().permission_mode.current;
    draft.follow_config(Config::with_model("xai", "grok-4.7", "xai-oauth"));

    assert_eq!(
        (
            mode,
            draft.origins().of(&auto),
            draft.options().fast_mode,
            draft.origins().of(&fast),
        ),
        (
            wire::PermissionMode::Auto,
            SettingOrigin::Chosen,
            Some(wire::FastModeOptions { enabled: true }),
            SettingOrigin::Chosen,
        )
    );
}

// Covers: a draft whose config chose no auth shows the provider's auth
// with credentials, as the daemon starts the session, and moves with a
// sign-in or sign-out while it is open; one whose config chose the auth,
// or whose model was picked, keeps it.
// Owner: session options (starting auth)
#[test]
fn a_draft_on_an_auth_nothing_chose_follows_the_credentials() {
    let (key, oauth) = ("xai-api-key", "xai-oauth");
    let auths = |auths: &[&str]| {
        auths
            .iter()
            .map(|auth| auth.to_string())
            .collect::<Vec<_>>()
    };
    let cases = [
        (
            "inferred",
            AuthOrigin::Inferred,
            false,
            [&[oauth][..], &[key]],
            [oauth, key],
        ),
        (
            "signed in beside a key",
            AuthOrigin::Inferred,
            false,
            [&[key][..], &[key, oauth]],
            [key, oauth],
        ),
        (
            "signed out",
            AuthOrigin::Inferred,
            false,
            [&[oauth][..], &[]],
            [oauth, key],
        ),
        (
            "chosen",
            AuthOrigin::Configured,
            false,
            [&[oauth][..], &[]],
            [key, key],
        ),
        (
            "picked",
            AuthOrigin::Inferred,
            true,
            [&[oauth][..], &[key]],
            [oauth, oauth],
        ),
    ];
    for (case, auth_origin, pick, [before, after], expected) in cases {
        let mut config = Config::default();
        config.set_conversation_model("xai".into(), "grok-4.7".into(), key.into(), auth_origin);
        let mut draft = DraftOptions::new(config, auths(before), Vec::new(), Vec::new());
        if pick {
            draft
                .set_model(&draft.options().model.current, /*auth*/ None)
                .unwrap();
        }
        let started = draft.options().model.auth;
        draft.set_available_auths(&auths(after));

        assert_eq!(
            [started, draft.options().model.auth],
            expected.map(str::to_owned),
            "{case}"
        );
    }
}

// Covers: a setting the daemon would refuse is refused before the session
// opens and leaves the draft as it was, so what the TUI shows is never a
// choice the session will not take.
// Owner: session options
#[test]
fn refused_settings_leave_the_draft_unchanged() {
    let mut draft = draft("openai-codex", "gpt-5.4", "codex");
    let before = draft.options();
    let unknown = wire::ModelRef {
        provider: "xai".into(),
        model: "no-such-model".into(),
    };
    let refused = [
        draft.set_fast_mode(true).is_err(),
        draft
            .set_permission_mode(wire::PermissionMode::Auto, &Config::default())
            .is_err(),
        draft.set_model(&unknown, None).is_err(),
    ];
    assert_eq!(refused, [true; 3]);
    assert_eq!(draft.options(), before);
}

/// `config.toml` with `model`, `reasoning`, and `permission_mode`.
fn file(model: &str, reasoning: rho_sdk::ReasoningLevel, mode: PermissionMode) -> Arc<Config> {
    Arc::new(Config {
        reasoning,
        permission_mode: mode,
        ..Config::with_model("openai-codex", model, "codex")
    })
}

// Covers: a choice holds in the next new session while `config.toml`
// configures that setting as when it was made, so an edit since a pick, or
// since the launch for the reasoning a model flag carries and for a bare
// `--auth`, wins over it, a pick made after an edit holds, and a launch flag
// naming the model always holds.
// Owner: session options
#[test]
fn a_choice_holds_until_config_changes_its_setting() {
    use rho_sdk::ReasoningLevel::{High, Low};
    use PermissionMode::{Bypass, Supervised};

    let launch = file("gpt-5.5", High, Bypass);
    let model = wire::SessionChange::Model {
        model: wire::ModelRef {
            provider: "openai-codex".into(),
            model: "gpt-5.4".into(),
        },
        auth: None,
        setup: false,
    };
    let reasoning = wire::SessionChange::Reasoning {
        level: wire::ReasoningLevel::High,
    };
    let permission = wire::SessionChange::PermissionMode {
        mode: wire::PermissionMode::Supervised,
    };
    let flags = || SettingOrigins::of_launch_flags([LaunchFlag::Model], Arc::clone(&launch));
    let auth_flag = || SettingOrigins::of_launch_flags([LaunchFlag::Auth], Arc::clone(&launch));
    let picked = |made_on: &Arc<Config>| {
        let mut picks = SettingOrigins::default();
        picks.choose(&permission, Arc::clone(made_on));
        picks
    };
    let edited = file("gpt-5.5", High, Supervised);
    let (config, carried, chosen) = (
        SettingOrigin::Config,
        SettingOrigin::Carried,
        SettingOrigin::Chosen,
    );
    // (origins, config.toml now, expected origins of model, reasoning,
    // and permission mode)
    let cases = [
        // A model flag holds; the reasoning it carries yields to an edit.
        (
            flags(),
            file("gpt-5.4", Low, Bypass),
            [chosen, config, config],
        ),
        (
            flags(),
            file("gpt-5.4", High, Bypass),
            [chosen, carried, config],
        ),
        // A bare `--auth` holds until an edit of the model.
        (auth_flag(), Arc::clone(&launch), [chosen, config, config]),
        (
            auth_flag(),
            file("gpt-5.4", High, Bypass),
            [config, config, config],
        ),
        // A pick holds until an edit of its setting after it.
        (
            picked(&launch),
            Arc::clone(&launch),
            [config, config, chosen],
        ),
        (
            picked(&launch),
            Arc::clone(&edited),
            [config, config, config],
        ),
        (
            picked(&edited),
            Arc::clone(&edited),
            [config, config, chosen],
        ),
    ];

    let held = cases
        .iter()
        .map(|(origins, now, _)| {
            let origins = origins.clone().holding_on(now);
            [&model, &reasoning, &permission].map(|change| origins.of(change))
        })
        .collect::<Vec<_>>();
    let expected = cases
        .iter()
        .map(|(.., expected)| *expected)
        .collect::<Vec<_>>();
    assert_eq!(held, expected);
}

// Covers: `/new` takes the config it reads then for every setting nobody
// chose, carries a chosen one, which then applies where the daemon takes
// it, while one chosen since must apply, so a carried setting the new
// session refuses never blocks every prompt.
// Owner: session options
#[test]
fn a_new_session_carries_only_chosen_settings() {
    let made_on = Arc::new(Config::default());
    let mut old = draft("openai-codex", "gpt-5.5", "codex");
    let permission = wire::SessionChange::PermissionMode {
        mode: wire::PermissionMode::Supervised,
    };
    old.set_permission_mode(wire::PermissionMode::Supervised, &made_on)
        .expect("supervised is offered");
    old.chose(&permission, Arc::clone(&made_on));
    let mut new = draft("openai-codex", "gpt-5.4", "codex");
    new.carry(&old.options(), old.origins());
    let fast = wire::SessionChange::FastMode { enabled: false };
    new.set_fast_mode(false).expect("fast mode turns off");
    new.chose(&fast, made_on);
    let options = new.options();
    let origins = [
        wire::SessionChange::Model {
            model: options.model.current.clone(),
            auth: None,
            setup: true,
        },
        permission,
        fast,
    ]
    .map(|change| new.origins().of(&change));

    assert_eq!(
        (
            options.model.current,
            options.permission_mode.current,
            origins,
        ),
        (
            wire::ModelRef {
                provider: "openai-codex".into(),
                model: "gpt-5.4".into(),
            },
            wire::PermissionMode::Supervised,
            [
                SettingOrigin::Config,
                SettingOrigin::Carried,
                SettingOrigin::Chosen,
            ],
        )
    );
}

// Covers: a mode change reads the classifier model as `config.toml` has it
// now, as the daemon does: one saved after the draft was made, as
// `/permissions auto` saves it, lets the draft take Auto, and a refusal
// leaves the draft on the classifier it had.
// Owner: session options
#[test]
fn auto_reads_the_classifier_saved_now() {
    let with_classifier = || {
        let mut config = Config::with_model("openai-codex", "gpt-5.5", "codex");
        config.set_internal_agent_model_config(
            PERMISSION_CLASSIFIER_AGENT_ID,
            InternalAgentModelConfig::new("openai-codex".into(), "gpt-5.5".into(), "codex".into()),
        );
        config
    };
    let new_draft =
        |config: Config| DraftOptions::new(config, vec!["codex".into()], Vec::new(), Vec::new());
    let cases = [
        (
            "saved since the draft",
            new_draft(Config::with_model("openai-codex", "gpt-5.5", "codex")),
            with_classifier(),
            true,
        ),
        (
            "an Auto refused keeps the draft's",
            new_draft(with_classifier()),
            Config::default(),
            false,
        ),
    ];
    for (case, mut draft, now, takes) in cases {
        let before = draft.options();

        let taken = draft
            .set_permission_mode(wire::PermissionMode::Auto, &now)
            .is_ok();

        assert_eq!(taken, takes, "{case}");
        if !takes {
            assert_eq!(
                draft.options().permission_mode.available,
                before.permission_mode.available,
                "{case}"
            );
        }
    }
}

// Covers: `/new` after a model change keeps the auth someone named, by the
// change, an earlier one or a flag, until config changes, and otherwise
// starts on the auth any new conversation on that model would.
// Owner: session options (starting auth)
#[test]
fn a_new_session_carries_an_auth_only_when_someone_named_it() {
    let (key, oauth) = ("xai-api-key", "xai-oauth");
    let config = |model: &str, named: Option<&str>| {
        let origin = match named {
            Some(_) => AuthOrigin::Configured,
            None => AuthOrigin::Inferred,
        };
        let mut config = Config::default();
        // A file that names none loads with the provider's default.
        let auth = named.unwrap_or(key).into();
        config.set_conversation_model("xai".into(), model.into(), auth, origin);
        config
    };
    let before = Arc::new(Config::default());
    let plain = Arc::new(config("grok-4.7", None));
    let names_key = Arc::new(config("grok-4.7", Some(key)));
    let names_account = Arc::new(config("grok-4.7", Some(oauth)));
    let unlisted = Arc::new(config("grok-not-listed", None));
    let picks = |picks: &[(Option<&str>, &Arc<Config>)]| {
        let mut origins = SettingOrigins::default();
        for (auth, made_on) in picks {
            let change = wire::SessionChange::Model {
                model: wire::ModelRef {
                    provider: "xai".into(),
                    model: "grok-4.5".into(),
                },
                auth: auth.map(str::to_owned),
                setup: false,
            };
            origins.choose(&change, Arc::clone(made_on));
        }
        origins
    };
    let flags = |auth: Option<&str>| {
        SettingOrigins::of_launch_flags([LaunchFlag::Model], Arc::clone(&before))
            .naming_auth(auth.map(str::to_owned))
    };
    // (case, origins, config.toml now, expected auth)
    let cases = [
        ("nobody", picks(&[(None, &plain)]), &plain, oauth),
        ("the pick", picks(&[(Some(key), &plain)]), &plain, key),
        (
            "an earlier pick",
            picks(&[(Some(key), &plain), (None, &plain)]),
            &plain,
            key,
        ),
        (
            "an earlier pick, before config named the account",
            picks(&[(Some(key), &before), (None, &names_account)]),
            &names_account,
            oauth,
        ),
        (
            "a pick, before config dropped the key",
            picks(&[(Some(key), &names_key), (None, &plain)]),
            &plain,
            oauth,
        ),
        (
            "a flag, then a pick",
            flags(Some(key)).with_picks(&picks(&[(None, &plain)])),
            &plain,
            key,
        ),
        ("no flag", flags(/*auth*/ None), &plain, oauth),
        ("config", picks(&[(None, &names_key)]), &names_key, key),
        (
            "nobody, config's own model on the key",
            picks(&[(None, &unlisted)]),
            &unlisted,
            oauth,
        ),
    ];
    // The session replaced ran on the key, the only credential then.
    let old = DraftOptions::new(
        config("grok-4.5", None),
        vec![key.into()],
        Vec::new(),
        Vec::new(),
    )
    .options();
    assert_eq!(old.model.auth, key);
    for (case, origins, file, expected) in cases {
        let auths = vec![key.into(), oauth.into()];
        let mut new = DraftOptions::new((**file).clone(), auths, Vec::new(), Vec::new());
        new.carry(&old, &origins.holding_on(file));
        let model = new.options().model;
        assert_eq!(
            (model.current.model.as_str(), model.auth.as_str()),
            ("grok-4.5", expected),
            "{case}"
        );
    }
}
