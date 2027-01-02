use super::*;

// Covers: a typed `yes` counts as much as `y`, a typo is asked about again
// rather than taken for an answer, and no answer at all is a no
// Owner: command confirmation
#[test]
fn only_a_yes_agrees_and_a_typo_is_asked_again() {
    for (typed, agreed, asked) in [
        ("y\n", true, 1),
        (" YES \n", true, 1),
        ("no\n", false, 1),
        ("\n", false, 1),
        ("", false, 1),
        ("yse\nyes\n", true, 2),
        ("yse\n", false, 2),
    ] {
        let mut output = Vec::new();
        let answer = ask_from("Delete?", &mut typed.as_bytes(), &mut output).unwrap();
        let output = String::from_utf8(output).unwrap();
        assert_eq!(
            (answer, output.matches("Delete?").count()),
            (agreed, asked),
            "{typed:?}"
        );
    }
}
