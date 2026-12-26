use pretty_assertions::assert_eq;
use serde_json::json;
use tempfile::TempDir;

use super::{parse_search_summary, SearchSummary};
use crate::{
    glob::{glob_search, GlobRequest},
    grep::{grep_search, GrepRequest},
    workspace_walk::IgnoreRules,
};

// Covers: a reworded search result loses its card's count, or counts paths,
// notes and a path's `:` as matches.
// Owner: pure unit (search text), over what the tools really write.
#[test]
fn reads_what_each_search_writes() {
    let dir = TempDir::new().unwrap();
    // Windows allows no `:` in a name; the text of a match holds one there.
    let odd = if cfg!(windows) { "odd.txt" } else { "o:1.txt" };
    std::fs::write(dir.path().join("a.txt"), "x\nneedle: 1\nneedle: 2\n").unwrap();
    std::fs::write(dir.path().join(odd), "3 files needle\n").unwrap();
    let grep = |arguments| {
        let request = GrepRequest::from_arguments(arguments).unwrap();
        let output = grep_search(dir.path(), ".", &request, IgnoreRules::Any, &|| false).unwrap();
        output.text().to_owned()
    };
    let glob = |arguments| {
        let request = GlobRequest::from_arguments(arguments).unwrap();
        let output = glob_search(dir.path(), ".", &request, IgnoreRules::Any, &|| false).unwrap();
        output.text().to_owned()
    };
    let matches = |found, shown, files| {
        Some(SearchSummary::Matches {
            found,
            shown,
            files,
        })
    };
    let files = |count| Some(SearchSummary::Files(count));
    let whole = grep(json!({"pattern": "needle"}));
    let (cut, _) = whole.rsplit_once("\n\n").unwrap();
    for (case, text, want) in [
        ("matches", whole.clone(), matches(3, 3, 2)),
        (
            "matches held back",
            grep(json!({"pattern": "needle:", "max_per_file": 1})),
            matches(2, 1, 1),
        ),
        (
            "counts",
            grep(json!({"pattern": "needle", "output_mode": "count"})),
            matches(3, 3, 2),
        ),
        (
            "paths",
            grep(json!({"pattern": "needle", "output_mode": "files_with_matches"})),
            files(2),
        ),
        (
            "no match",
            grep(json!({"pattern": "absent"})),
            matches(0, 0, 0),
        ),
        ("glob", glob(json!({"pattern": "*.txt"})), files(2)),
        (
            "glob cut short",
            glob(json!({"pattern": "*.txt", "max_results": 1})),
            files(1),
        ),
        ("no file", glob(json!({"pattern": "*.zip"})), files(0)),
        ("summary lost", format!("{cut}\n[truncated]"), None),
    ] {
        assert_eq!(parse_search_summary(&text), want, "{case}: {text}");
    }
}
