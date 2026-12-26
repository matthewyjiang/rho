//! Reads back what a search found from the text `grep` and `glob` return:
//! all a replayed call has kept of it.

/// What a finished `grep` or `glob` call says it found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchSummary {
    /// Matching lines, `shown` of them in the text, in `files` files.
    Matches { found: u64, shown: u64, files: u64 },
    /// Files alone: `glob`, and `grep` listing paths.
    Files(u64),
}

/// Reads the summary `grep_format` and `glob` write. The rows above it can't
/// be counted instead: they mix matches with paths and notes, and a path may
/// hold a `:`. `None` when the text has no summary, as when it was cut at
/// the output limit.
pub fn parse_search_summary(content: &str) -> Option<SearchSummary> {
    if content.starts_with("no matches for '") {
        return Some(SearchSummary::Matches {
            found: 0,
            shown: 0,
            files: 0,
        });
    }
    if content.starts_with("no files matching '") {
        return Some(SearchSummary::Files(0));
    }
    let summary = content.trim_end().lines().next_back()?;
    let words: Vec<&str> = summary.split(' ').collect();
    let (found, shown, files) = match words[..] {
        [files, "files", ..] => return files.parse().ok().map(SearchSummary::Files),
        [found, "matches", "in", files, "files", ..] => (found, found, files),
        [shown, "matches", "shown", found, "total)", "in", files, "files", ..] => {
            (found.strip_prefix('(')?, shown, files)
        }
        _ => return None,
    };
    Some(SearchSummary::Matches {
        found: found.parse().ok()?,
        shown: shown.parse().ok()?,
        files: files.parse().ok()?,
    })
}

#[cfg(test)]
#[path = "search_summary_tests.rs"]
mod tests;
