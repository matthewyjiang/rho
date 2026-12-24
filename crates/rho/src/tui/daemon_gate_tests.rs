use super::*;
use crate::commands::COMMANDS;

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
