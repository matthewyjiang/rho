use pretty_assertions::assert_eq;
use rho_sdk::tool::ProcessResult;

use super::*;

const CAPPED: &str = "30 matches in 1 files:\n\na.rs:1:fn a\n  +5 more in a.rs";
const LOG: &str = "[full output: ~/.local/share/rtk/tee/1_cargo_test.log]";

// Covers: a result `rtk` shortened passing for the whole output, and a note on
// one that is whole
// Owner: pure unit (what rtk 1.x does with each command)
#[test]
fn a_cut_is_known_from_the_command_and_its_output() {
    let v1 = Release::V1;
    let log = format!("1 failed\n{LOG}\n");
    for (command, release, exit_code, stdout, expected) in [
        // Never shortened.
        ("rtk read a.rs", v1, 0, "fn a", None),
        ("cd x && rtk read a.rs --head-lines 5", v1, 0, "fn a", None),
        // A search says so when it is.
        ("rtk grep -n fn a.rs", v1, 0, "1:fn a", None),
        ("rtk grep -n fn a.rs", v1, 0, CAPPED, Some(Cut::Certain)),
        (
            "cat a | rtk grep b",
            v1,
            0,
            "b\n[rtk] output capped at 200 results",
            Some(Cut::Certain),
        ),
        ("rtk grep -nE 'a|b' a.rs || echo no", v1, 0, "1:a", None),
        (
            "rtk grep -rn fn src | head -5; rtk read b",
            v1,
            0,
            "1:fn a",
            None,
        ),
        // Its reader may drop the line that says so.
        (
            "rtk grep -rn fn src | tail -5",
            v1,
            0,
            "1:fn a",
            Some(Cut::Possible),
        ),
        (
            "rtk grep a src | rtk grep b",
            v1,
            0,
            "1:ab",
            Some(Cut::Possible),
        ),
        // Others may shorten without a word.
        ("rtk git log -3", v1, 0, "abc fix", Some(Cut::Possible)),
        ("rtk read a.rs; rtk ls", v1, 0, "fn a", Some(Cut::Possible)),
        (
            "rtk git show",
            v1,
            0,
            "+a\n[full diff: rtk git diff --no-compact]",
            Some(Cut::Certain),
        ),
        (
            "bash -c \"rtk grep a b | sort\"",
            v1,
            0,
            "a",
            Some(Cut::Possible),
        ),
        ("rtk grep a b # don't", v1, 0, "a", Some(Cut::Possible)),
        // `rtk` ends the output with where all of it is.
        ("cd rtk && rtk cargo test", v1, 101, log.as_str(), None),
        (
            "rtk ls && rtk cargo test",
            v1,
            101,
            log.as_str(),
            Some(Cut::Certain),
        ),
        (
            "for a in x y; do cd $a; rtk cargo test; done",
            v1,
            101,
            log.as_str(),
            Some(Cut::Certain),
        ),
        // Of one that worked, that may not be all.
        ("rtk docker ps", v1, 0, log.as_str(), Some(Cut::Certain)),
        ("rtk grep rtk README.md", v1, 0, "a", None),
        // It finds nothing in a binary file.
        ("rtk grep a b", v1, 1, "", Some(Cut::Possible)),
        // What a search found isn't what `rtk` says.
        ("rtk grep -h full a.rs", v1, 0, LOG, None),
        // Versions that weren't looked at, or shortened these without a word.
        (
            "rtk read a.rs",
            Release::Other,
            0,
            "fn a",
            Some(Cut::Possible),
        ),
        ("rtk grep a b", Release::Other, 0, "a", Some(Cut::Possible)),
    ] {
        let run = ProcessResult::new(Some(exit_code), stdout, "");
        let rewrite = Rewrite::new(command, release);
        assert_eq!(rewrite.cut(Some(&run)), expected, "{command}: {stdout}");
    }

    let read = Rewrite::new("rtk read a b", v1);
    let undecoded = "cat: b: invalid utf-8 sequence of 1 bytes from index 3";
    for (exit_code, stdout, stderr, expected) in [
        (1, "a", undecoded, Some(Cut::Certain)),
        (1, undecoded, "", Some(Cut::Certain)),
        // Before a command that works.
        (0, "a", undecoded, Some(Cut::Certain)),
        // A file that quotes it.
        (0, undecoded, "", None),
        (
            1,
            "a",
            "cat: b: No such file or directory (os error 2)",
            None,
        ),
    ] {
        let run = ProcessResult::new(Some(exit_code), stdout, stderr);
        assert_eq!(read.cut(Some(&run)), expected, "{stdout}, {stderr}");
    }
    assert_eq!(read.cut(/*finished*/ None), None);

    let search = Rewrite::new("rtk grep a b", v1);
    let lost = ProcessResult::new(Some(0), "a", "").with_truncated(true);
    assert_eq!(search.cut(Some(&lost)), Some(Cut::Possible));
    assert_eq!(search.cut(/*finished*/ None), Some(Cut::Possible));
}

// Covers: a line on commands `rtk` drops nothing of, or none on their forms
// of which it does
// Owner: pure unit (what rtk 1.x does with each command)
#[test]
fn only_forms_that_lose_nothing_go_without_a_note() {
    for (command, expected) in [
        ("rtk git status --short", Cuts::Never),
        (
            "cd x && rtk git -C y status --porcelain 2>&1 | head",
            Cuts::Never,
        ),
        ("rtk git status", Cuts::Unmarked),
        ("rtk git status -sb", Cuts::Unmarked),
        ("rtk git status --short -sb", Cuts::Unmarked),
        ("rtk git diff --stat", Cuts::Unmarked),
        ("rtk wc -l a.rs 2>/dev/null; echo b", Cuts::Never),
        ("rtk wc -l a.rs b.rs", Cuts::Unmarked),
        ("rtk wc -l *.rs", Cuts::Unmarked),
        ("rtk wc -l -w a.rs", Cuts::Unmarked),
        ("rtk gh api x --jq '.[] | .id'", Cuts::Never),
        ("rtk gh pr view 1", Cuts::Unmarked),
        ("rtk git status -s && rtk ls", Cuts::Unmarked),
    ] {
        assert_eq!(Rewrite::scan(command).cuts, expected, "{command}");
    }
}
