use pretty_assertions::assert_eq;
use rho_protocol::LoginId;

use super::{DaemonLogin, LoginSubject, PromptSource};
use crate::app::endpoint_login::{HostLogin, SavedHost};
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

// Covers: switching sessions during an AWS login puts back the profile and
// region it replaced, and a second login started meanwhile is refused
// before it saves anything, so it takes over neither the first one's
// settings nor what puts them back.
// Owner: TUI side of a login the daemon runs
#[test]
fn leaving_an_aws_login_puts_back_what_it_replaced() {
    let mut app = test_app();
    let repository = app.info.services.config_repository.clone();
    let region = |app: &crate::tui::App| {
        let config = app.info.services.config_repository.load().unwrap();
        config
            .providers
            .aws_region("aws-bedrock")
            .map(str::to_owned)
    };
    let aws = rho_providers::model::catalog::login_target_for_auth("aws-login").unwrap();
    let login = |region: &str| {
        HostLogin::bedrock_aws(&repository, aws.clone(), None, region)
            .unwrap()
            .0
    };
    SavedHost::save(login("us-west-2"), &repository)
        .unwrap()
        .keep();
    app.daemon_login = Some(DaemonLogin {
        id: LoginId::new("login-1"),
        target: LoginSubject::Provider(aws.clone()),
        prompt: PromptSource::Daemon {
            label: "AWS".into(),
            heading: "AWS login".into(),
        },
        cancelling: false,
        shown: None,
        host: Some(SavedHost::save(login("eu-west-1"), &repository).unwrap()),
    });

    let second = login("ap-south-1");
    assert!(app.prepare_daemon_login(Some(second), "AWS").is_none());
    assert_eq!(region(&app).as_deref(), Some("eu-west-1"));

    app.drop_daemon_login();
    assert_eq!(region(&app).as_deref(), Some("us-west-2"));
}
