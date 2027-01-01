use std::collections::BTreeMap;
use std::time::Instant;

use pretty_assertions::assert_eq;

use rho_providers::model::catalog::ModelSelection;
use rho_providers::model::provider_models::with_provider_models_cache_dir_for_tests;
use rho_providers::reasoning::ReasoningLevel;

use super::super::InteractiveModelSelection;
use crate::tui::{tests::test_app, ComposerMode, Entry, StreamKind};
use rho_sessions::{
    config::agent_keys::ADVISOR_AGENT_ID, config::agent_keys::DECISION_SCREEN_ID,
    config::InternalAgentModelConfig, model_aliases::ModelAliases,
};

fn aliases(entries: &[(&str, &str)]) -> ModelAliases {
    ModelAliases::from_entries(
        entries
            .iter()
            .map(|(name, target)| (name.to_string(), target.to_string()))
            .collect::<BTreeMap<_, _>>(),
    )
    .unwrap()
}

// Covers: an alias resolves before catalog lookup; a bare alias target keeps
// the current provider and auth.
// Owner: interactive model selection
#[test]
fn resolves_aliases_before_interactive_model_lookup() {
    for (alias, target, provider, auth) in [
        ("deep", "openai-codex/gpt-5.6-sol", "openai", "api-key"),
        ("fast", "gpt-5.6-sol", "openai-codex", "codex"),
    ] {
        let mut app = test_app();
        app.info.runtime.model_aliases = aliases(&[(alias, target)]);

        let resolved = app
            .resolve_model_selection(&format!("@{alias}"), provider, auth)
            .unwrap();

        assert_eq!(
            resolved,
            InteractiveModelSelection {
                selection: ModelSelection {
                    provider: "openai-codex".into(),
                    model: "gpt-5.6-sol".into(),
                    auth: "codex".into(),
                    from_catalog: true,
                },
                alias: Some(alias.into()),
            },
            "@{alias}"
        );
    }
}

#[test]
fn reports_undefined_alias_in_interactive_model_lookup() {
    let app = test_app();

    let error = app
        .resolve_model_selection(
            "@missing",
            &app.info.runtime.provider,
            &app.info.runtime.auth,
        )
        .unwrap_err();

    assert_eq!(
        error.to_string(),
        "model alias '@missing' is not defined; define it in [model.aliases] or use a concrete model reference"
    );
}

// Covers: first internal-agent model pick does not materialize definition defaults.
// Owner: internal agent model selection
#[test]
fn selecting_an_internal_agent_model_keeps_reasoning_unset_by_default() {
    let mut app = test_app();

    app.select_internal_agent_model(
        ADVISOR_AGENT_ID,
        Some(ModelSelection {
            provider: "openai".into(),
            model: "gpt-5.5".into(),
            auth: "api-key".into(),
            from_catalog: true,
        }),
    )
    .unwrap();

    let stored = app
        .info
        .runtime
        .internal_agents
        .get(ADVISOR_AGENT_ID)
        .expect("advisor model stored");
    assert_eq!(stored.reasoning, None);
    assert_eq!(
        app.info
            .services
            .config_repository
            .load()
            .unwrap()
            .internal_agent_model(ADVISOR_AGENT_ID)
            .and_then(|model| model.reasoning),
        None
    );
}

// Covers: an explicit reasoning override is carried across model switches.
// Owner: internal agent model selection
#[test]
fn selecting_an_internal_agent_model_carries_explicit_reasoning() {
    let mut app = test_app();
    let mut previous =
        InternalAgentModelConfig::new("anthropic".into(), "claude-old".into(), "api-key".into());
    previous.reasoning = Some(ReasoningLevel::High);
    app.info
        .runtime
        .internal_agents
        .insert(ADVISOR_AGENT_ID.into(), previous);

    app.select_internal_agent_model(
        ADVISOR_AGENT_ID,
        Some(ModelSelection {
            provider: "openai".into(),
            model: "gpt-5.5".into(),
            auth: "api-key".into(),
            from_catalog: true,
        }),
    )
    .unwrap();

    assert_eq!(
        app.info
            .runtime
            .internal_agents
            .get(ADVISOR_AGENT_ID)
            .and_then(|model| model.reasoning),
        Some(ReasoningLevel::High)
    );
}

// Covers: a model picked in `/agents` pins the auth the TUI worked out for
// it, or drops the one the entry named.
// Owner: internal agent model selection
#[test]
fn picking_an_internal_agent_model_saves_only_an_auth_the_entry_named() {
    for (named, picked, saved) in [
        (None, "xai-oauth", None),
        (Some("xai-oauth"), "xai-oauth", Some("xai-oauth")),
        // Its credentials are gone, so the pick moved on.
        (Some("xai-api-key"), "xai-oauth", None),
    ] {
        for id in [ADVISOR_AGENT_ID, DECISION_SCREEN_ID] {
            let mut app = test_app();
            if let Some(auth) = named {
                app.info.runtime.internal_agents.insert(
                    id.into(),
                    InternalAgentModelConfig::new("xai".into(), "old".into(), auth.into()),
                );
            }
            let entry = app.picked_internal_agent_model(
                id,
                ModelSelection {
                    provider: "xai".into(),
                    model: "grok-4.7".into(),
                    auth: picked.into(),
                    from_catalog: true,
                },
            );
            assert_eq!(
                entry.rho().and_then(|rho| rho.configured_auth()),
                saved,
                "{id} {named:?}"
            );
        }
    }

    // As the file keeps it.
    let mut app = test_app();
    app.select_internal_agent_model(
        ADVISOR_AGENT_ID,
        Some(ModelSelection {
            provider: "xai".into(),
            model: "grok-4.7".into(),
            auth: "xai-oauth".into(),
            from_catalog: true,
        }),
    )
    .unwrap();
    let saved = app.info.services.config_repository.load().unwrap();
    let entry = saved.internal_agent_model(ADVISOR_AGENT_ID).unwrap();
    assert_eq!(entry.rho().unwrap().configured_auth(), None);
}

fn with_empty_provider_models_cache<T>(f: impl FnOnce() -> T) -> T {
    let cache = tempfile::tempdir().unwrap();
    with_provider_models_cache_dir_for_tests(cache.path().to_path_buf(), f)
}

/// Opens the conversation model picker while idle: with no cached models,
/// it reports them missing instead.
fn open_idle_model_picker(app: &mut crate::tui::App) {
    app.refresh_available_auths();
    if app.conversation_model_picker().items.is_empty() {
        app.report_missing_cached_provider_models();
    }
}

/// [`open_idle_model_picker`] while a turn runs.
fn open_model_picker_during_turn(app: &mut crate::tui::App) {
    app.refresh_available_auths();
    if app.conversation_model_picker_during_run().items.is_empty() {
        app.report_missing_cached_provider_models();
    }
}

fn last_notice(app: &crate::tui::App) -> &str {
    if let Some(notice) = app.chat.streams.pending_notices.last() {
        return notice;
    }
    match app.chat.last() {
        Some(Entry::Notice(text)) => text,
        other => panic!("expected a transcript notice, got {other:?}"),
    }
}

// Covers: an empty /model picker persists one transcript notice (not a
// toast only), and repeating the row re-toasts instead of stacking notices.
// Owner: tui model picker
#[test]
fn empty_model_picker_leaves_one_transcript_notice() {
    with_empty_provider_models_cache(|| {
        let mut app = test_app();
        open_idle_model_picker(&mut app);

        assert!(
            matches!(
                app.chat.entries(),
                [Entry::Notice(text)] if !text.is_empty()
            ),
            "empty model cache must leave a transcript notice: {:?}",
            app.chat.entries()
        );
        assert!(!app.status().is_empty());
        assert!(matches!(app.input_ui.composer(), ComposerMode::Input));

        open_idle_model_picker(&mut app);

        assert!(
            matches!(app.chat.entries(), [Entry::Notice(_)]),
            "a second empty picker press must re-toast, not append: {:?}",
            app.chat.entries()
        );
        assert!(app.status_overlay.is_some());
    });
}

// Covers: wait-until-refresh copy must follow session busy, not only ProviderTurn
// Owner: tui model picker
#[test]
fn empty_model_picker_wait_clause_follows_busy_session() {
    with_empty_provider_models_cache(|| {
        let idle = {
            let mut app = test_app();
            open_idle_model_picker(&mut app);
            last_notice(&app).to_string()
        };
        let mut app = test_app();
        app.begin_provider_turn_ui();
        open_model_picker_during_turn(&mut app);
        assert!(app.chat.streams.pending_notices.is_empty());
        assert_ne!(
            last_notice(&app),
            idle.as_str(),
            "a provider turn must keep the wait clause while refresh is blocked"
        );
    });
}

// Covers: repeated empty /model during a turn queues one notice after the complete stream
// Owner: tui model picker
#[test]
fn empty_model_picker_during_turn_does_not_split_a_live_stream() {
    with_empty_provider_models_cache(|| {
        let mut app = test_app();
        app.begin_provider_turn_ui();
        app.chat.streams.current_stream_kind = Some(StreamKind::Assistant);
        app.chat
            .streams
            .push_delta(StreamKind::Assistant, "held assistant tail", Instant::now());

        open_model_picker_during_turn(&mut app);
        open_model_picker_during_turn(&mut app);

        assert!(app.chat.entries().is_empty());
        assert_eq!(app.chat.streams.pending_notices.len(), 1);
        app.chat
            .streams
            .push_delta(StreamKind::Assistant, " continues", Instant::now());
        app.chat.finish_streams();
        assert!(app.chat.streams.pending_notices.is_empty());

        assert!(
            matches!(
                app.chat.entries(),
                [Entry::Assistant(assistant), Entry::Notice(notice)]
                    if assistant.text == "held assistant tail continues" && !notice.is_empty()
            ),
            "notice must follow the flushed assistant row, not split it: {:?}",
            app.chat.entries()
        );
        assert!(app.chat.streams.assistant_stream.pending_text().is_empty());
        assert_eq!(app.chat.streams.current_stream_kind, None);
        assert!(matches!(app.input_ui.composer(), ComposerMode::Input));
        assert!(app.status_overlay.is_some());

        // Already-emitted text is retained for final-answer reconciliation,
        // but must not make a later notice wait for another stream boundary.
        app.insert_entry(&Entry::Notice("after stream".into()));
        assert!(app.chat.streams.pending_notices.is_empty());
        assert!(matches!(app.chat.last(), Some(Entry::Notice(text)) if text == "after stream"));
    });
}
