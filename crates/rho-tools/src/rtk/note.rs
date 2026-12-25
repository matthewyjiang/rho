//! The line on top of a result that `rtk` shortened, or may have: what an
//! agent reads as all of a command's output must not be a part of it.
//!
//! What `rtk` does with each command was read in its source and tried with
//! 1.1.0. Its own record of a run is no help: it counts tokens, in a database
//! that all sessions share.

use rho_sdk::tool::ProcessResult;

use super::Release;

/// Starts a command that is to run without `rtk`, all of it: `rtk` itself
/// looks at the variable for one command of a chain only.
#[cfg(not(windows))]
const TURN_OFF: &str = "RTK_DISABLED=1";
#[cfg(windows)]
const TURN_OFF: &str = "$env:RTK_DISABLED=1";

/// How each note starts. A result's text starts with a label otherwise.
const START: &str = "[rtk ";

/// More than any note and its line end take, as a test makes sure.
pub(crate) const MAX_BYTES: usize = 100;

/// Whether the agent asked for `command` as it is, as a note says to.
pub(super) fn turns_off(command: &str) -> bool {
    command
        .strip_prefix(TURN_OFF)
        .is_some_and(|rest| rest.starts_with(|ch: char| ch == ';' || ch.is_whitespace()))
}

/// `text` under `note`, where no cut of a long output reaches it.
pub(crate) fn on_top(note: Option<String>, text: String) -> String {
    match note {
        Some(note) => format!("{note}\n{text}"),
        None => text,
    }
}

/// `text` without the note [`on_top`] put there, for a card.
pub(crate) fn without_note(text: &str) -> &str {
    match text.split_once('\n') {
        Some((note, rest)) if note.starts_with(START) => rest,
        _ => text,
    }
}

/// A command as `rtk` changed it.
#[derive(Debug)]
pub(crate) struct Rewrite {
    cuts: Cuts,
    /// Whether `rtk` runs just once in it. Only then is what it says at the end
    /// about all of the output.
    runs_once: bool,
}

/// What the output says about lines `rtk` left out, from the best case.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Cuts {
    /// It leaves none out, but for a file it can't decode.
    Never,
    /// A search: it says what it left out, but not that it skipped a binary
    /// file. Too rare to doubt each search for, that counts only where the
    /// agent would take the result for "not found".
    Search,
    /// Maybe nothing: `rtk git log` drops lines without a word.
    Unmarked,
}

impl Rewrite {
    pub(super) fn new(command: &str, release: Release) -> Self {
        let mut rewrite = Self::scan(command);
        // Before 1.0, `rtk grep` and `rtk read` shortened without saying so.
        if release == Release::Other {
            rewrite.cuts = Cuts::Unmarked;
        }
        rewrite
    }

    /// The note for a result, from what the command printed if it `finished`.
    pub(crate) fn note(&self, finished: Option<&ProcessResult>) -> Option<String> {
        let what = match self.cut(finished)? {
            Cut::Certain => "shortened this",
            Cut::Possible => "may have shortened this",
        };
        Some(format!(
            "{START}{what}; for all of it, start the command with `{TURN_OFF};`]"
        ))
    }

    /// Whether the result needs a note. `None` too where `rtk` wrote one.
    fn cut(&self, finished: Option<&ProcessResult>) -> Option<Cut> {
        let Some(run) = finished else {
            return (self.cuts != Cuts::Never).then_some(Cut::Possible);
        };
        // After `2>&1`, and from a host's terminal, stdout has it. There a file
        // may quote it too, so the command must have failed.
        let failed = run.exit_code() != Some(0);
        if run.stderr().lines().any(is_undecoded_file)
            || failed && run.stdout().lines().any(is_undecoded_file)
        {
            return Some(Cut::Certain);
        }
        if self.runs_once && names_full_output(run) {
            return None;
        }
        let mut lines = run.stdout().lines().chain(run.stderr().lines());
        let (is_cut, in_doubt) = match self.cuts {
            Cuts::Never => return None,
            // Its other lines are what it found, which may quote a hint.
            Cuts::Search => (lines.any(heads_cut_search), run.stdout().is_empty()),
            Cuts::Unmarked => (
                lines.any(|line| heads_cut_search(line) || is_hint(line)),
                true,
            ),
        };
        if is_cut {
            return Some(Cut::Certain);
        }
        // Where output was lost, so may be the line that tells.
        (in_doubt || run.is_truncated()).then_some(Cut::Possible)
    }
}

/// That `rtk` left out some of the output.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cut {
    Certain,
    Possible,
}

/// Whether `rtk` ends the output with where all of it is. Only a failed
/// command's file is sure to have it all: that of `docker ps` lacks columns.
fn names_full_output(run: &ProcessResult) -> bool {
    let last = run.stdout().trim_end().lines().next_back();
    run.exit_code() != Some(0) && last.is_some_and(|line| line.starts_with("[full output: "))
}

/// Whether `line` is one that only a shortened search has:
/// `12 matches in 3 files:` on top, or where a piped one stopped.
fn heads_cut_search(line: &str) -> bool {
    let is_number = |text: &str| text.parse::<u64>().is_ok();
    line.starts_with("[rtk] output capped at ")
        || line
            .strip_suffix(" files:")
            .and_then(|line| line.split_once(" matches in "))
            .is_some_and(|(matches, files)| is_number(matches) && is_number(files))
}

/// Whether `line` says that `rtk read` printed none of a file that isn't
/// UTF-8, which `cat` prints. Mended in 1.2.0.
fn is_undecoded_file(line: &str) -> bool {
    line.starts_with("cat: ")
        && (line.contains(": invalid utf-8 sequence ")
            || line.contains(": incomplete utf-8 byte sequence "))
}

/// Whether `line` ends with how to get what `rtk` left out.
fn is_hint(line: &str) -> bool {
    line.ends_with(']')
        && [
            "[see remaining: ",
            "[full output: ",
            "[full diff: rtk ",
            " hidden: rtk recall ",
        ]
        .iter()
        .any(|hint| line.contains(hint))
}

impl Rewrite {
    /// Reads what `command` runs through `rtk` 1.x. In doubt, as inside
    /// quotes, that is [`Cuts::Unmarked`]. `rtk` leaves commands alone that
    /// write to a file.
    fn scan(command: &str) -> Self {
        let (mut cuts, mut runs) = (Cuts::Never, 0);
        let mut quote = None;
        let mut after_word = false;
        // Another `rtk` before the next command is an argument.
        let mut has_run = false;
        let mut chars = command.char_indices().peekable();
        while let Some((at, ch)) = chars.next() {
            let rest = &command[at..];
            has_run &= !";|&\n".contains(ch);
            let run = rest
                .strip_prefix("rtk ")
                .filter(|_| !after_word && !has_run)
                // Not a folder's name, as in `cd rtk && ls`.
                .filter(|run| run.starts_with(char::is_alphanumeric));
            if let Some(run) = run {
                has_run = true;
                runs += 1;
                cuts = cuts.max(match run.split_whitespace().next() {
                    _ if quote.is_some() => Cuts::Unmarked,
                    Some("read" | "proxy" | "bypass") => Cuts::Never,
                    Some("grep" | "rg") => Cuts::Search,
                    _ if drops_nothing(run) => Cuts::Never,
                    _ => Cuts::Unmarked,
                });
            }
            after_word = !(ch.is_whitespace() || ";|&(\"'".contains(ch));
            match (quote, ch) {
                (Some(open), _) if ch == open => quote = None,
                (Some('\''), _) => {}
                (_, '\\') => {
                    chars.next();
                }
                (None, '"' | '\'') => quote = Some(ch),
                (None, '|') if chars.next_if(|(_, next)| *next == '|').is_some() => {}
                (None, '|') if cuts == Cuts::Search => {
                    // `head` keeps the line that tells, the first. Others may not.
                    let reader = rest[1..].split_whitespace().next();
                    if reader.map(|word| word.trim_end_matches(';')) != Some("head") {
                        cuts = Cuts::Unmarked;
                    }
                }
                _ => {}
            }
        }
        if quote.is_some() {
            cuts = Cuts::Unmarked;
        }
        // A loop or a function may run its one `rtk` again.
        let may_repeat = command.contains('{')
            || command
                .split(|ch: char| !ch.is_alphanumeric())
                .any(|word| word == "done");
        Self {
            cuts,
            runs_once: runs == 1 && !may_repeat,
        }
    }
}

/// Whether `rtk` 1.x drops nothing of what `run`, a command after `rtk`,
/// prints, read in its source for the commands agents run most. Not here,
/// though they look harmless: `git status -sb` and `git diff --stat` lose
/// Git's warnings, and `ls` names that end in a dot.
fn drops_nothing(run: &str) -> bool {
    let command = run.split([';', '|', '&', '\n']).next().unwrap_or_default();
    let words: Vec<&str> = command
        .split_whitespace()
        .filter(|word| !word.starts_with("2>"))
        .collect();
    let is_plain = !command.contains(['"', '\'', '\\', '$', '*', '?', '[', '{', '<']);
    match words.as_slice() {
        // Handed on as they are.
        ["gh", "api" | "release", ..] | ["gh", "pr", "ready", ..] => true,
        // Only the name of its one file goes.
        ["wc", "-l" | "-w" | "-c" | "-m", files @ ..] => {
            is_plain && files.len() <= 1 && !files.iter().any(|file| file.starts_with('-'))
        }
        ["git", "status", flags @ ..] | ["git", "-C", _, "status", flags @ ..] => {
            let is_short =
                |flag: &&str| matches!(*flag, "-s" | "--short" | "--porcelain" | "--porcelain=v1");
            is_plain
                && flags.iter().any(is_short)
                && flags
                    .iter()
                    .all(|flag| !flag.starts_with('-') || is_short(flag) || *flag == "--")
        }
        _ => false,
    }
}

#[cfg(test)]
#[path = "note_tests.rs"]
mod tests;
