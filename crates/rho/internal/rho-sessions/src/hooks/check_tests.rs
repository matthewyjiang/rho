use pretty_assertions::assert_eq;

use super::*;

/// A user's hooks file with `hooks`, each an ID (none for `""`) and an event.
fn file(hooks: &[(&str, &str)]) -> String {
    let entries = hooks.iter().map(|(id, on)| {
        let id = match *id {
            "" => String::new(),
            id => format!("id = \"{id}\"\n"),
        };
        format!(
            "\n[[hook]]\n{id}on = \"{on}\"\ncommand = [\"rho-hook-fixture\"]\ntimeout = \"1s\"\n"
        )
    });
    format!("version = 1\n{}", entries.collect::<String>())
}

// Covers: a save lands when every wrong entry it leaves was there before,
// unchanged, and it wrote none of them itself; so a file with several is fixed
// one at a time, and none is added, changed or copied.
// Owner: hooks files.
#[test]
fn a_save_may_leave_a_wrong_entry_only_as_it_was() {
    let right = ("a", "after_tool_use");
    let (wrong, other) = (("a", "nope"), ("b", "nope"));
    let same_id = ("a", "before_tool_use");
    let nameless = ("", "after_tool_use");
    let two = Some(vec![wrong, other]);
    let lands = Ok(());
    let refused = |id: &str| Err(Some(id.to_owned()));
    let cases = [
        (
            "one of two is fixed",
            two.clone(),
            vec![right, other],
            vec!["a"],
            lands.clone(),
        ),
        (
            "one of two is removed",
            two.clone(),
            vec![other],
            vec![],
            lands.clone(),
        ),
        (
            "a right one joins",
            Some(vec![other]),
            vec![other, right],
            vec!["a"],
            lands.clone(),
        ),
        (
            "both stay in a whole-file save",
            two.clone(),
            vec![other, wrong],
            vec![],
            lands.clone(),
        ),
        (
            "one mistake becomes another",
            two.clone(),
            vec![("a", "never"), other],
            vec![],
            refused("a"),
        ),
        (
            "it writes one as wrong as it was",
            two,
            vec![wrong, other],
            vec!["a"],
            refused("a"),
        ),
        (
            "a wrong one joins",
            Some(vec![right]),
            vec![right, other],
            vec![],
            refused("b"),
        ),
        (
            "a wrong one is copied",
            Some(vec![other]),
            vec![other, other],
            vec![],
            refused("b"),
        ),
        ("there was no file", None, vec![other], vec![], refused("b")),
        // The second hook of an ID is the wrong one.
        (
            "the first of an ID is written",
            Some(vec![right, same_id]),
            vec![("a", "session_completed"), same_id],
            vec!["a"],
            lands.clone(),
        ),
        (
            "the first of an ID goes",
            Some(vec![right, same_id]),
            vec![same_id],
            vec![],
            lands.clone(),
        ),
        (
            "a fix would stop the next of its ID",
            Some(vec![wrong, right]),
            vec![same_id, right],
            vec!["a"],
            refused("a"),
        ),
        (
            "one without an ID stays",
            Some(vec![nameless, wrong]),
            vec![nameless, right],
            vec!["a"],
            lands,
        ),
        (
            "one without an ID joins",
            Some(vec![right]),
            vec![right, nameless],
            vec![],
            Err(None),
        ),
    ];
    let cases = cases.map(|(case, before, after, written, expected)| {
        (
            case,
            before.map(|hooks| file(&hooks)),
            file(&after),
            written,
            expected,
        )
    });
    let nan = |hook| file(&[other, hook]).replacen("\"1s\"", "nan", 1);
    for (case, before, after, written, expected) in cases.into_iter().chain([
        (
            "an unchanged NaN stays",
            Some(nan(wrong)),
            nan(right),
            vec!["a"],
            Ok(()),
        ),
        (
            "a NaN changes to infinity",
            Some(nan(wrong)),
            nan(right).replace("nan", "inf"),
            vec!["a"],
            refused("b"),
        ),
    ]) {
        // Every line moves, which no wrong entry is judged by.
        let save = HooksSave {
            before: before.as_deref(),
            edited: &EditedHooks {
                text: format!("# Edited.\n{after}"),
                written: written.into_iter().map(str::to_owned).collect(),
            },
        };
        let saved = save.check_user(Path::new("hooks.toml"));
        assert_eq!(saved.map_err(|error| error.hook_id), expected, "{case}");
    }
}

// Covers: a file no entry could be read from excuses no wrong entry after it.
// Owner: hooks files.
#[test]
fn an_unreadable_file_excuses_nothing() {
    let save = HooksSave {
        before: Some("version = ["),
        edited: &EditedHooks {
            text: file(&[("a", "nope")]),
            written: std::collections::BTreeSet::new(),
        },
    };
    assert!(save.check_user(Path::new("hooks.toml")).is_err());
}
