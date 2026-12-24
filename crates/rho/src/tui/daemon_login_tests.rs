use rho_protocol::LoginId;

use super::{DaemonLogin, LoginSubject, PromptSource};
use crate::tui::{tests::test_app, ComposerMode, PendingLoginComposer, PendingLoginStage};

// Covers: Esc on a sign-in still preparing its prompt cancels it, and a
// prompt the daemon sent before that cancel landed must not take the
// composer back or add its notices, as if the sign-in still ran.
// Owner: TUI side of a login the daemon runs
#[test]
fn a_prompt_after_esc_does_not_bring_the_login_back() {
    for target in [
        LoginSubject::McpServer("upsy".into()),
        LoginSubject::Provider(
            rho_providers::model::catalog::login_target_for_auth("xai-oauth").unwrap(),
        ),
    ] {
        let mut app = test_app();
        app.daemon_login = Some(DaemonLogin {
            id: LoginId::new("login-1"),
            target,
            prompt: PromptSource::Daemon {
                label: "test login".into(),
                heading: "test login".into(),
            },
            cancelling: true,
            shown: None,
            host: None,
        });

        app.show_daemon_login_prompt(rho_protocol::LoginPrompt {
            // Unreachable, should a regression open it.
            url: "http://127.0.0.1:9/authorize".into(),
            user_code: None,
            url_with_code: None,
            instruction: "Use your browser to sign in.".into(),
        });

        assert!(matches!(app.input_ui.composer(), ComposerMode::Input));
        assert!(app.history.entries().is_empty());
    }
}

// Covers: an approval that took a pending sign-in's composer leaves it
// unseen once answered, where Esc no longer reaches it; starting it again
// shows its composer again rather than only saying it is in progress.
// Owner: TUI side of a login the daemon runs
#[test]
fn starting_a_hidden_login_again_shows_it() {
    let mut app = test_app();
    let shown = PendingLoginComposer {
        label: "MCP server upsy".into(),
        stage: PendingLoginStage::Preparing,
    };
    app.daemon_login = Some(DaemonLogin {
        id: LoginId::new("login-1"),
        target: LoginSubject::McpServer("upsy".into()),
        prompt: PromptSource::Daemon {
            label: "MCP server upsy".into(),
            heading: "MCP server upsy".into(),
        },
        cancelling: false,
        shown: Some(shown),
        host: None,
    });

    assert!(app.refuse_second_daemon_login());

    assert!(matches!(
        app.input_ui.composer(),
        ComposerMode::InteractivePending(PendingLoginComposer {
            stage: PendingLoginStage::Preparing,
            ..
        })
    ));
    assert!(app.history.entries().is_empty());
}
