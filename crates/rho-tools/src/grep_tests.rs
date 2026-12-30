use pretty_assertions::assert_eq;
use serde_json::json;
use tempfile::TempDir;

use super::{grep_search, truncate_chars, GrepRequest, IgnoreRules, MAX_FILE_BYTES};
use crate::tool::{compact_display_path, resolve_path, ToolError};

/// Runs grep the way the SDK adapter does: parse, resolve the root against the
/// workspace, then walk.
fn call_grep(dir: &TempDir, args: serde_json::Value) -> Result<String, ToolError> {
    let request = GrepRequest::from_arguments(args)?;
    let root = resolve_path(dir.path(), &request.path);
    let display = compact_display_path(dir.path(), &request.path);
    grep_search(&root, &display, &request, IgnoreRules::Any, &|| false)
        .map(|output| output.text().to_owned())
}

// Covers: Windows PowerShell redirection must produce searchable text.
// Owner: PowerShell to grep boundary
#[cfg(windows)]
#[test]
fn grep_finds_powershell_redirection() {
    let dir = TempDir::new().unwrap();
    let output = std::process::Command::new("powershell.exe")
        .current_dir(dir.path())
        .args(["-NoProfile", "-NonInteractive", "-Command"])
        .arg(crate::powershell::wrapped_command(
            "'needle' > a.txt; 'second' >> a.txt; \
             'needle' | Out-File old.txt -Encoding Unicode; 'second' >> old.txt",
        ))
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let results = [".", "a.txt", "old.txt"]
        .map(|path| call_grep(&dir, json!({"pattern": "^(needle|second)", "path": path})).unwrap());
    for result in &results {
        assert!(
            result.contains("1 | needle") && result.contains("2 | second"),
            "{results:?}, bytes: {:?}",
            std::fs::read(dir.path().join("a.txt")).unwrap()
        );
    }
}

// Covers: a byte order mark is not part of the first line.
// Owner: grep file decoding
#[test]
fn anchored_search_handles_byte_order_marks() {
    let dir = TempDir::new().unwrap();
    let text = "\u{feff}needle 🦀\r\n";
    for bytes in [
        text.as_bytes().to_vec(),
        text.encode_utf16().flat_map(u16::to_le_bytes).collect(),
        text.encode_utf16().flat_map(u16::to_be_bytes).collect(),
    ] {
        std::fs::write(dir.path().join("a.txt"), bytes).unwrap();
        let result = call_grep(&dir, json!({"pattern": "^needle 🦀$"})).unwrap();
        assert!(result.contains("1 | needle 🦀"), "{result}");
    }
}

fn write(dir: &TempDir, relative: &str, content: &str) {
    let path = dir.path().join(relative);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, content).unwrap();
}

// Covers: max_per_file must suppress extras without dropping the file
// Owner: pure unit (grep limits)
#[test]
fn max_per_file_suppresses_extra_hits() {
    let dir = TempDir::new().unwrap();
    write(&dir, "hits.rs", "hit\nhit\nhit\n");

    let content = call_grep(&dir, json!({"pattern": "hit", "max_per_file": 1})).unwrap();

    assert_eq!(
        content,
        "\
hits.rs
1 | hit
... +2 more in this file

1 matches shown (3 total) in 1 files (1 files truncated by max_per_file; raise max_per_file or narrow the pattern)"
    );
}

#[test]
fn invalid_regex_and_output_mode_error() {
    let dir = TempDir::new().unwrap();
    let err = call_grep(&dir, json!({"pattern": "("})).unwrap_err();
    match err {
        ToolError::Message(message) => assert!(message.contains("invalid pattern"), "{message}"),
        other => panic!("unexpected {other:?}"),
    }

    let err = call_grep(&dir, json!({"pattern": "x", "output_mode": "nope"})).unwrap_err();
    match err {
        ToolError::Message(message) => {
            assert!(message.contains("invalid output_mode"), "{message}")
        }
        other => panic!("unexpected {other:?}"),
    }
}

#[test]
fn max_results_splits_a_file_and_reports_the_remainder() {
    let dir = TempDir::new().unwrap();
    write(&dir, "a.txt", "hit\nhit\nhit\n");

    let content = call_grep(&dir, json!({"pattern": "hit", "max_results": 2})).unwrap();
    assert_eq!(
        content,
        "\
a.txt
1 | hit
2 | hit
... +1 more in this file

2 matches shown (3 total) in 1 files (result limit reached; narrow the pattern, path, or glob)"
    );
}

// Covers: skipped files are omitted in walks but diagnosed when named
// Owner: pure unit (grep safety)
#[test]
fn reports_skipped_files_only_when_named() {
    let dir = TempDir::new().unwrap();
    std::fs::write(dir.path().join("bin.dat"), b"a\0b\nx\n").unwrap();
    std::fs::write(dir.path().join("bad.txt"), b"needle\n\xff").unwrap();
    let oversized = dir.path().join("huge.txt");
    {
        let file = std::fs::File::create(&oversized).unwrap();
        file.set_len(MAX_FILE_BYTES + 1).unwrap();
    }
    write(&dir, "ok.txt", "needle\n");

    let content = call_grep(&dir, json!({"pattern": "needle|x"})).unwrap();
    assert!(content.contains("ok.txt"), "{content}");
    assert!(!content.contains("bin.dat"), "{content}");
    assert!(!content.contains("huge.txt"), "{content}");
    assert!(!content.contains("bad.txt"), "{content}");

    for path in ["bin.dat", "bad.txt", "huge.txt"] {
        let err = call_grep(&dir, json!({"pattern": "needle|x", "path": path})).unwrap_err();
        assert!(matches!(err, ToolError::Message(_)), "{path}: {err:?}");
    }
}

// Covers: files_with_matches must still honor MAX_FILE_BYTES when the first line hits
// Owner: pure unit (grep safety)
#[test]
fn files_with_matches_excludes_oversized_files_that_match_early() {
    let dir = TempDir::new().unwrap();
    let huge = dir.path().join("huge.txt");
    std::fs::write(&huge, b"needle\n").unwrap();
    {
        let file = std::fs::OpenOptions::new().write(true).open(&huge).unwrap();
        file.set_len(MAX_FILE_BYTES + 1).unwrap();
    }
    write(&dir, "ok.txt", "needle\n");

    let content = call_grep(
        &dir,
        json!({"pattern": "needle", "output_mode": "files_with_matches"}),
    )
    .unwrap();
    assert!(content.contains("ok.txt"), "{content}");
    assert!(!content.contains("huge.txt"), "{content}");
}

// Covers: gitignore and hidden defaults are security boundaries
// Owner: pure unit (grep path policy)
#[test]
fn honors_gitignore_and_include_hidden() {
    let dir = TempDir::new().unwrap();
    write(&dir, ".gitignore", "secret.txt\n");
    write(&dir, "secret.txt", "needle\n");
    write(&dir, "visible.txt", "needle\n");
    write(&dir, ".hidden/dot.txt", "needle\n");

    let default = call_grep(&dir, json!({"pattern": "needle"})).unwrap();
    assert!(default.contains("visible.txt"), "{default}");
    assert!(!default.contains("secret.txt"), "{default}");
    assert!(!default.contains(".hidden"), "{default}");

    let hidden = call_grep(&dir, json!({"pattern": "needle", "include_hidden": true})).unwrap();
    assert!(hidden.contains(".hidden/dot.txt"), "{hidden}");
    assert!(!hidden.contains("secret.txt"), "{hidden}");
}

// Covers: cancel mid-walk must not look like a normal empty result without marker
// Owner: pure unit (grep cancellation)
#[test]
fn cancellation_stops_the_walk_and_is_reported() {
    let dir = TempDir::new().unwrap();
    write(&dir, "a.txt", "needle\n");
    let request = GrepRequest::from_arguments(json!({"pattern": "needle"})).unwrap();
    let out = grep_search(dir.path(), ".", &request, IgnoreRules::Any, &|| true)
        .unwrap()
        .text()
        .to_owned();
    assert_eq!(out, "no matches for 'needle' under . (cancelled)");
}

// Covers: path pointing at a file must search that file, and a glob still
// filters it, instead of returning no matches
// Owner: pure unit (grep path handling)
#[test]
fn file_path_searches_the_named_file() {
    let dir = TempDir::new().unwrap();
    write(&dir, "src/other.rs", "needle other\n");
    write(&dir, "src/lib.rs", "needle nested\n");
    let matched = "\
src/lib.rs
1 | needle nested

1 matches in 1 files"
        .to_string();

    for (case, args, expected) in [
        (
            "no glob",
            json!({"pattern": "needle", "path": "src/lib.rs"}),
            matched.clone(),
        ),
        (
            "matching glob",
            json!({"pattern": "needle", "path": "src/lib.rs", "glob": "*.rs"}),
            matched,
        ),
        (
            "no match in text",
            json!({"pattern": "absent", "path": "src/lib.rs"}),
            "no matches for 'absent' under src/lib.rs".to_string(),
        ),
        (
            "non-matching glob",
            json!({"pattern": "needle", "path": "src/lib.rs", "glob": "*.txt"}),
            "no matches for 'needle' under src/lib.rs".to_string(),
        ),
    ] {
        assert_eq!(call_grep(&dir, args).unwrap(), expected, "{case}");
    }
}

// Covers: truncate_chars bounds multibyte UTF-8 strings at character boundaries
// Owner: pure unit (grep truncate_chars)
#[test]
fn truncate_chars_respects_char_boundaries() {
    assert_eq!(truncate_chars("hello", 10), "hello");
    assert_eq!(truncate_chars("hello world", 5), "hello…");
    assert_eq!(truncate_chars("🦀🦀🦀🦀", 2), "🦀🦀…");
    assert_eq!(truncate_chars("café", 3), "caf…");
    assert_eq!(truncate_chars("", 5), "");
}

// Covers: files_with_matches / count still skip binaries and respect gitignore
// Owner: pure unit (grep early-exit modes)
#[test]
fn early_exit_modes_skip_binary_and_gitignore() {
    let dir = TempDir::new().unwrap();
    write(&dir, ".gitignore", "secret.txt\n");
    write(&dir, "secret.txt", "needle\n");
    write(&dir, "visible.txt", "needle\n");
    std::fs::write(dir.path().join("bin.dat"), b"needle\0x\n").unwrap();

    let binary: Vec<_> = "\u{feff}needle\0x\n"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    std::fs::write(dir.path().join("wide.dat"), binary).unwrap();

    for mode in ["files_with_matches", "count"] {
        let content = call_grep(&dir, json!({"pattern": "needle", "output_mode": mode})).unwrap();
        assert!(content.contains("visible.txt"), "{mode}: {content}");
        assert!(!content.contains("secret.txt"), "{mode}: {content}");
        assert!(!content.contains("wide.dat"), "{mode}: {content}");
        assert!(!content.contains("bin.dat"), "{mode}: {content}");
    }
}

// Covers: files_with_matches can stop after the first hit in a file
// Owner: pure unit (grep output modes)
#[test]
fn files_with_matches_lists_each_file_once() {
    let dir = TempDir::new().unwrap();
    write(&dir, "a.txt", "hit\nhit\n");
    write(&dir, "b.txt", "miss\n");
    write(&dir, "c.txt", "hit\n");
    let content = call_grep(
        &dir,
        json!({"pattern": "hit", "output_mode": "files_with_matches"}),
    )
    .unwrap();
    assert_eq!(
        content,
        "\
a.txt
c.txt

2 files"
    );
}
