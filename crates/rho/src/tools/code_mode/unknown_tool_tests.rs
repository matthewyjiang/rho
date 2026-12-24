use pretty_assertions::assert_eq;

use super::UnknownTool;

// `search` ends `tool_search` after a `_`, so the self-call check must come
// first.
const REGISTERED: [&str; 5] = ["process", "remind_process", "bash", "read_file", "search"];

fn unknown(requested: &str, suggestion: Option<&str>) -> Result<(), UnknownTool> {
    Err(UnknownTool::Unregistered {
        requested: requested.to_owned(),
        suggestion: suggestion.map(str::to_owned),
    })
}

// Covers: a name a proxy rewrote suggests the one registered name it ends
// with, after `_` or `__`; several such names, an undelimited suffix or no
// match suggest nothing; a registered name is never an error; a script
// calling `codemode` or `tool_search` is told it cannot, even where a
// suffix would match
// Owner: codemode nested-call names
#[test]
fn an_unknown_name_suggests_only_a_unique_delimited_suffix() {
    let cases = [
        (
            "mcp__great_regular__kind_bash",
            unknown("mcp__great_regular__kind_bash", Some("bash")),
        ),
        (
            "mcp__great_regular__read_file",
            unknown("mcp__great_regular__read_file", Some("read_file")),
        ),
        // `process` and `remind_process` both end it.
        (
            "mcp__great_regular__remind_process",
            unknown("mcp__great_regular__remind_process", None),
        ),
        ("subprocess", unknown("subprocess", None)),
        ("frobnicate", unknown("frobnicate", None)),
        ("remind_process", Ok(())),
        (
            "codemode",
            Err(UnknownTool::SelfCall("codemode".to_owned())),
        ),
        (
            "tool_search",
            Err(UnknownTool::SelfCall("tool_search".to_owned())),
        ),
    ];
    for (requested, expected) in cases {
        assert_eq!(
            UnknownTool::check(requested, REGISTERED),
            expected,
            "{requested}"
        );
    }
}
