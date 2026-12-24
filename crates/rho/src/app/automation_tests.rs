use std::io;

use rho_protocol::{AnswerStop, TurnOutcome};

use super::{outcome_exit, prompt_from_reader};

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
