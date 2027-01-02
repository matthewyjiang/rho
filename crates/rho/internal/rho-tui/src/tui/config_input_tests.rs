use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use rho_providers::{
    auth::login_prompt::LoginPrompt,
    model::provider_models::with_provider_models_cache_dir_for_tests,
};

use crate::tui::{
    host_view::View,
    setup_screen::{SetupScreen, SetupStep},
    tests::test_app,
    ComposerMode, InlineChoicePending, PendingLoginComposer, PendingLoginFinish, PendingLoginStage,
};

fn pending() -> PendingLoginComposer {
    PendingLoginComposer {
        label: "Codex".into(),
        stage: PendingLoginStage::Prompted {
            prompt: LoginPrompt::device_code(
                "https://auth.example/device",
                "WD4E-T6MC",
                None,
                "Visit this URL and enter the code.",
            ),
            finish: PendingLoginFinish::ProviderCallback,
        },
    }
}

// Covers: Ctrl+C during pending login must fall through so quit still works
// Owner: login composer input
#[test]
fn ctrl_c_during_pending_login_is_not_swallowed() {
    let mut app = test_app();
    app.input_ui
        .set_composer(ComposerMode::InteractivePending(pending()));
    pretty_assertions::assert_eq!(
        app.handle_interactive_pending_key(KeyEvent::new(
            KeyCode::Char('c'),
            KeyModifiers::CONTROL
        ))
        .unwrap(),
        false
    );
    pretty_assertions::assert_eq!(
        app.handle_interactive_pending_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::NONE))
            .unwrap(),
        true
    );
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CancelOccupant {
    Session,
    SignIn,
    ChooseModel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CancelComposer {
    Input,
    /// The provider list, while the daemon is asked for it.
    Providers,
    Picker,
}

fn cancel_occupant(app: &crate::tui::App) -> CancelOccupant {
    match app.window.focused() {
        View::Setup(screen) => match screen.step() {
            SetupStep::SignIn => CancelOccupant::SignIn,
            SetupStep::ChooseModel => CancelOccupant::ChooseModel,
        },
        View::Session => CancelOccupant::Session,
        View::Right(_)
        | View::Sessions(_)
        | View::Panel(_)
        | View::Attach { .. }
        | View::Peek { .. } => {
            panic!("unexpected exclusive occupant after login cancel")
        }
    }
}

fn cancel_composer(app: &crate::tui::App) -> CancelComposer {
    match app.input_ui.composer() {
        ComposerMode::Input => CancelComposer::Input,
        ComposerMode::Picker(_) => CancelComposer::Picker,
        ComposerMode::InlineChoice(modal)
            if matches!(modal.pending, InlineChoicePending::Providers) =>
        {
            CancelComposer::Providers
        }
        other => panic!("unexpected composer after login cancel: {other:?}"),
    }
}

fn set_cancel_occupant(app: &mut crate::tui::App, occupant: CancelOccupant) {
    app.window.close_whole();
    app.window.show(match occupant {
        CancelOccupant::Session => View::Session,
        CancelOccupant::SignIn => View::Setup(SetupScreen::at(SetupStep::SignIn)),
        CancelOccupant::ChooseModel => View::Setup(SetupScreen::at(SetupStep::ChooseModel)),
    });
}

fn test_app_with_selectable_model() -> crate::tui::App {
    let app = test_app();
    // OpenAI models come from a cache these unit tests do not populate.
    // xAI is a static-catalog provider, so a stored key makes models selectable.
    rho_providers::credentials::save_provider_api_key(
        app.credential_store.as_ref(),
        "xai",
        "xai-test",
    )
    .unwrap();
    app
}

// Covers: Esc on a login overlay restores that setup step's picker (not
// dismiss_setup_screen); with no selectable models, ChooseModel returns
// to the provider picker instead of leaving a stale overlay.
// Owner: login composer input
#[test]
fn cancelling_login_overlay_restores_setup_picker_or_session_input() {
    // Cached Ollama/OpenAI lists make ChooseModel look populated on machines
    // that have already refreshed models. An empty cache matches CI and the
    // no-models fallback. xAI still works: it is a static catalog.
    let cache = tempfile::tempdir().unwrap();
    // Never driven, so no daemon is asked for the providers.
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _runtime = runtime.enter();
    with_provider_models_cache_dir_for_tests(cache.path().to_path_buf(), || {
        let occupants = [
            (
                CancelOccupant::SignIn,
                CancelOccupant::SignIn,
                CancelComposer::Providers,
                false,
            ),
            (
                CancelOccupant::Session,
                CancelOccupant::Session,
                CancelComposer::Input,
                false,
            ),
            (
                CancelOccupant::ChooseModel,
                CancelOccupant::ChooseModel,
                CancelComposer::Picker,
                true,
            ),
            (
                CancelOccupant::ChooseModel,
                CancelOccupant::SignIn,
                CancelComposer::Providers,
                false,
            ),
        ];
        for (start, expected_occupant, expected_composer, selectable_model) in occupants {
            let mut app = if selectable_model {
                test_app_with_selectable_model()
            } else {
                test_app()
            };
            set_cancel_occupant(&mut app, start);
            app.input_ui
                .set_composer(ComposerMode::InteractivePending(pending()));
            app.handle_interactive_pending_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE))
                .unwrap();
            pretty_assertions::assert_eq!(
                (cancel_occupant(&app), cancel_composer(&app)),
                (expected_occupant, expected_composer),
                "cancel from {start:?} selectable_model={selectable_model}"
            );
        }
    });
}
