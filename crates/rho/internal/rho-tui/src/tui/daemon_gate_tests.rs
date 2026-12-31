use super::*;
use crate::tui::tests::test_app;
use rho_sessions::commands::COMMANDS;

// Covers: a mistyped command is told from a word that only looks like one,
// so `/modle` is not sent to the model and `/tmp` is.
// Owner: pure unit (command name matching)
#[test]
fn one_slip_from_a_command_is_a_mistyping_and_anything_else_is_not() {
    for (name, meant) in [
        ("modle", Some("model")),
        ("Modl", Some("model")),
        ("modell", Some("model")),
        ("nodel", Some("model")),
        ("hepl", Some("help")),
        ("tmp", None),
        ("etc", None),
        ("home", None),
        ("dev", None),
        ("usr", None),
        ("tools", None),
        ("model", None),
        ("", None),
    ] {
        let found = COMMANDS
            .iter()
            .map(|command| command.name)
            .find(|command| is_one_slip_from(name, command));
        assert_eq!(found, meant, "/{name}");
    }
}

// Covers: Enter again on a refused message adds no second row, while another
// refusal does.
// Owner: transcript rows of a refusal; in a PTY the second one leaves
// nothing on screen to wait for.
#[test]
fn a_repeated_refusal_adds_one_row() {
    let mut app = test_app();
    let rows = ["a", "a", "b"].map(|notice| {
        app.refuse_slash_word(notice.into());
        app.history.entries().len()
    });

    assert_eq!(rows, [1, 1, 2]);
}
