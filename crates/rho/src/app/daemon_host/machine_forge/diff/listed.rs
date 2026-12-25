//! A file of GitHub's list of what a pull request changes, written as git
//! would write its patch.

use rho_protocol::methods::{LeftOutFile, LeftOutWhy};
use serde::Deserialize;

use crate::app::pull_requests::{quoted, Cut, Cutter};

/// The blob of an empty file.
const EMPTY_BLOB: &str = "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391";

/// One entry of `pulls/<number>/files`.
#[derive(Deserialize)]
pub(super) struct ListedFile {
    filename: String,
    /// Where it was, for one renamed or copied.
    previous_filename: Option<String>,
    status: Status,
    /// Its blob, the old one if it was removed. Null when only its mode
    /// changed.
    sha: Option<String>,
    additions: u64,
    deletions: u64,
    /// Its hunks, with no newline after the last line. Absent for a file
    /// with no changed lines, a binary one and one GitHub takes for too
    /// large.
    patch: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Status {
    Added,
    Removed,
    Renamed,
    Copied,
    /// `modified`, `changed` and `unchanged`.
    #[serde(other)]
    Modified,
}

/// What the `entries` of the whole list change, cut to `limit` bytes. A
/// file that changed in a way the list doesn't show is left out.
pub(super) fn cut(entries: Vec<ListedFile>, limit: u64) -> Cut {
    let mut cutter = Cutter::new(limit);
    // A file that turned into a link, or back, has two entries in a row.
    for file in entries.chunk_by(|one, next| one.filename == next.filename) {
        if file.iter().all(ListedFile::shows_all) {
            for entry in file {
                entry.push_to(&mut cutter);
            }
        } else {
            cutter.leave_out(LeftOutFile::new(
                file[0].filename.as_str(),
                file.iter().map(|entry| entry.additions).sum(),
                file.iter().map(|entry| entry.deletions).sum(),
                LeftOutWhy::NoText,
            ));
        }
    }
    cutter.end()
}

impl ListedFile {
    /// Whether its header and hunks say what changed in it.
    fn shows_all(&self) -> bool {
        let hunks = self.patch.as_deref().unwrap_or_default();
        let lines = |sign: char| {
            let changed = hunks.split('\n').filter(|line| line.starts_with(sign));
            changed.count() as u64
        };
        if (lines('+'), lines('-')) != (self.additions, self.deletions) {
            return false;
        }
        // Without hunks, only an empty file's header says it all. The list
        // doesn't say that a file is binary, so one that changed as it moved
        // reads as one that only moved (Homebrew/brew's
        // `concurrent_ruby.jar`), nor which mode a file has whose mode alone
        // changed.
        let empty = matches!(self.status, Status::Added | Status::Removed)
            && self.sha.as_deref() == Some(EMPTY_BLOB);
        self.patch.is_some() || empty
    }

    fn push_to(&self, cutter: &mut Cutter) {
        cutter.push(self.header().as_bytes());
        if let Some(hunks) = self.patch.as_deref().filter(|hunks| !hunks.is_empty()) {
            cutter.push(hunks.as_bytes());
            cutter.push(b"\n");
        }
    }

    /// The lines above the hunks. The list doesn't give some of what git
    /// writes there:
    ///
    /// - File modes. An added or deleted file reads as a plain one, `100644`,
    ///   since git's format needs a mode there. A changed mode isn't written.
    /// - The blobs before and after, and how alike a renamed file is: no
    ///   `index` or `similarity index` line.
    /// - Bytes that aren't UTF-8, which GitHub gives as U+FFFD.
    fn header(&self) -> String {
        let new = self.filename.as_str();
        let old = self.previous_filename.as_deref().unwrap_or(new);
        let (a, b) = (quoted("a/", old), quoted("b/", new));
        let mut header = format!("diff --git {a} {b}\n");
        match self.status {
            Status::Added => header.push_str("new file mode 100644\n"),
            Status::Removed => header.push_str("deleted file mode 100644\n"),
            Status::Renamed | Status::Copied => {
                let how = match self.status {
                    Status::Copied => "copy",
                    _ => "rename",
                };
                let (from, to) = (quoted("", old), quoted("", new));
                header.push_str(&format!("{how} from {from}\n{how} to {to}\n"));
            }
            Status::Modified => {}
        }
        if self.patch.is_some() {
            // git ends a name with a space in it with a tab, so what reads
            // the patch knows where it ends.
            let side = |name: String| match name.contains(' ') {
                true => format!("{name}\t"),
                false => name,
            };
            let nowhere = || "/dev/null".to_owned();
            let from = match self.status {
                Status::Added => nowhere(),
                _ => side(a),
            };
            let to = match self.status {
                Status::Removed => nowhere(),
                _ => side(b),
            };
            header.push_str(&format!("--- {from}\n+++ {to}\n"));
        }
        header
    }
}
