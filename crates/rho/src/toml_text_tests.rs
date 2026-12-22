//! Covers: what a TOML failure says never holds the text it is about, only
//! where that is and what the file should say instead.
//! Owner: TOML failure wording.

use std::collections::BTreeMap;

use pretty_assertions::assert_eq;
use serde::Deserialize;

use super::*;

/// In a file only a test writes; no real key.
const TOKEN: &str = "sk-MADEUP-7f3a";

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
#[expect(dead_code, reason = "only whether it reads matters")]
struct Settings {
    mode: Option<Mode>,
    count: Option<u8>,
    env: Option<BTreeMap<String, String>>,
    checked: Option<Checked>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Mode {
    Auto,
    Plan,
}

/// Its loader breaks the rule and quotes what it was given.
#[derive(Debug, Deserialize)]
#[serde(try_from = "String")]
struct Checked;

impl TryFrom<String> for Checked {
    type Error = String;

    fn try_from(value: String) -> Result<Self, String> {
        Err(format!("cannot use {value}"))
    }
}

#[test]
fn a_problem_says_where_and_what_would_be_right_without_the_text() {
    let cases = [
        (
            format!("mode = \"auto\"\nenv = {{ TOKEN = \"{TOKEN} }}\n"),
            "invalid basic string, expected `\"` (line 2, column 33)",
        ),
        (
            format!("mode = \"{TOKEN}\"\n"),
            "expected `auto` or `plan` (line 1, column 8)",
        ),
        (
            format!("count = \"{TOKEN}\"\n"),
            "expected u8 (line 1, column 9)",
        ),
        (
            format!("env = \"{TOKEN}, expected u8\"\n"),
            "expected a map (line 1, column 7)",
        ),
        (
            "count = 700\n".to_owned(),
            "expected u8 (line 1, column 9)",
        ),
        (
            format!("checked = \"{TOKEN}\"\n"),
            "has a value rho does not take (line 1, column 11)",
        ),
        (
            "\ncuont = 7\n".to_owned(),
            "unknown field `cuont`, expected one of `mode`, `count`, `env`, `checked` (line 2, column 1)",
        ),
    ];
    for (text, expected) in cases {
        let problem = from_str::<Settings>(&text).unwrap_err().to_string();
        assert_eq!(problem, expected, "{text}");
        // Syntax errors aside, a document or a value read again says as much,
        // the place aside when the text is gone.
        match (document(&text), text.parse::<toml::Table>()) {
            (Ok(read), Ok(table)) => {
                let again = [
                    from_table::<Settings>(read.as_table().clone(), None)
                        .unwrap_err()
                        .to_string(),
                    from_value::<Settings>(table.into())
                        .unwrap_err()
                        .to_string(),
                ];
                assert!(
                    !again.iter().any(|problem| problem.contains(TOKEN)),
                    "{again:?}"
                );
            }
            (Err(problem), Err(_)) => assert_eq!(problem.to_string(), expected, "{text}"),
            (read, table) => panic!("{text}: {read:?} but {table:?}"),
        }
    }
}

#[test]
fn a_place_is_the_value_or_the_nearest_table_above_a_missing_one() {
    let text = "top = 1\n\n[a.b]\nc = \"é\"\nd = { e = 2 }\n";
    let cases: [(&[&str], Option<(usize, usize)>); 5] = [
        (&["top"], Some((1, 7))),
        (&["a", "b", "c"], Some((4, 5))),
        (&["a", "b", "d", "e"], Some((5, 11))),
        (&["a", "b", "missing"], Some((3, 4))),
        (&["missing"], None),
    ];
    for (path, expected) in cases {
        assert_eq!(
            position(text, path),
            expected.map(|(line, column)| Position { line, column }),
            "{path:?}"
        );
    }
}
