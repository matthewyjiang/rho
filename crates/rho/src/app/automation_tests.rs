use std::io;

use rho_protocol::{AnswerStop, TurnOutcome};

use super::{outcome_exit, prompt_from_reader, AutomationExit};

#[test]
fn prompt_requires_input() {
    let mut stdin = io::empty();
    let error = prompt_from_reader(Vec::new(), /*read_stdin*/ false, &mut stdin).unwrap_err();

    assert!(error.to_string().contains("requires a prompt"));
}

// Covers: an answer a content filter stopped exits as the failure it is, and
// one cut off at the output limit still counts as an answer
// Owner: automation exit contract
#[test]
fn only_a_filtered_answer_fails_the_run() {
    let exit = |stop| {
        outcome_exit(&TurnOutcome::Answered {
            text: "partial".into(),
            stop,
        })
        .err()
        .map(|exit| exit.exit_code())
    };

    assert_eq!(
        [AnswerStop::Refusal, AnswerStop::MaxTokens].map(exit),
        [Some(1), None]
    );
}

// Covers: a run that failed for want of a sign-in names the shell's command
// where the shared message leaves it to the client, and only there.
// Owner: automation exit contract
#[test]
fn a_failed_sign_in_names_the_shell_command_the_message_leaves_out() {
    let told = |exit: AutomationExit, provider, auth| exit.naming_login(provider, auth).to_string();
    assert_eq!(
        [
            told(
                AutomationExit::authentication("expired"),
                "aws-bedrock",
                "aws-login"
            ),
            told(
                AutomationExit::authentication("run /login xai"),
                "xai",
                "xai-oauth"
            ),
            told(
                AutomationExit::other("disk full"),
                "aws-bedrock",
                "aws-login"
            ),
        ],
        [
            "expired. To sign in, run `rho login aws-login`",
            "run /login xai",
            "disk full",
        ]
    );
}
