//! What a pull request changes, as `rho/forge/diff` answers it: a patch in
//! git's format cut to whole files within a limit ([`Cutter`]), with the
//! files left out of it named.

mod path;

use rho_protocol::methods::{LeftOutFile, LeftOutWhy};

pub(crate) use self::path::quoted;
use self::path::{name, renamed_to};

/// Where each file's patch starts. A line of a file's text never does: it
/// has a `+`, a `-` or a space before it.
pub(super) const FILE_START: &[u8] = b"diff --git ";

/// The most bytes of JSON the files left out are named in; any more are only
/// counted. They go in one answer, whose line may have 16 MiB
/// (`MAX_LINE_BYTES`).
//
// GitHub's list of the 3,000 files it names of kubernetes/kubernetes#24242
// makes 0.4 MB, so this names over 50,000 such files.
const NAMED_MAX_BYTES: usize = 8 << 20;

/// What a pull request changes, as far as it was read.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Changes {
    /// The pull request's head commit it was read at.
    pub(crate) head_oid: String,
    /// How many files it changes, named here or not.
    pub(crate) files: u64,
    pub(crate) cut: Cut,
}

/// A patch as a [`Cutter`] leaves it.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Cut {
    /// The leading whole files that fit in the limit.
    pub(crate) patch: Vec<u8>,
    /// How many files the patch had, those left out included.
    pub(crate) seen: u64,
    /// Those not in `patch`, in order.
    pub(crate) left_out: Vec<LeftOutFile>,
    /// Whether the limit left out a file.
    pub(crate) over: bool,
}

/// Cuts a patch to the leading whole files that fit in a limit, and names
/// the rest with their counts. It takes the patch in pieces of any size and
/// holds no more of it than the limit and one line. (`rho/git/diff` stops at
/// its limit instead, with no need to name the rest.)
pub(crate) struct Cutter {
    limit: u64,
    /// The whole files kept, then what came of the file under way.
    patch: Vec<u8>,
    /// How much of `patch` is whole files.
    whole: usize,
    /// Whether a file didn't fit: nothing after it is kept.
    over: bool,
    files: u64,
    file: Option<File>,
    /// What came of the line under way.
    line: Vec<u8>,
    left_out: Vec<LeftOutFile>,
    /// How much of [`NAMED_MAX_BYTES`] `left_out` takes.
    named: usize,
}

/// A file whose patch is under way.
struct File {
    /// The line it starts with.
    start: Vec<u8>,
    path: String,
    /// Whether its header is over, so a `+` or `-` starts a changed line.
    in_text: bool,
    additions: u64,
    deletions: u64,
}

impl Cutter {
    pub(crate) fn new(limit: u64) -> Self {
        Self {
            limit,
            patch: Vec::new(),
            whole: 0,
            over: false,
            files: 0,
            file: None,
            line: Vec::new(),
            left_out: Vec::new(),
            named: 0,
        }
    }

    /// Takes in the patch's next bytes. Those before its first file are
    /// dropped.
    pub(crate) fn push(&mut self, bytes: &[u8]) {
        for part in bytes.split_inclusive(|&byte| byte == b'\n') {
            self.line.extend_from_slice(part);
            if part.ends_with(b"\n") {
                self.end_line();
            }
        }
    }

    /// Names a file, after those pushed, that has no patch to push.
    pub(crate) fn leave_out(&mut self, file: LeftOutFile) {
        self.end_line();
        self.end_file();
        self.files += 1;
        self.name(file);
    }

    /// Ends the patch.
    pub(crate) fn end(mut self) -> Cut {
        self.end_line();
        self.end_file();
        Cut {
            patch: self.patch,
            seen: self.files,
            left_out: self.left_out,
            over: self.over,
        }
    }

    fn end_line(&mut self) {
        let mut line = std::mem::take(&mut self.line);
        if line.starts_with(FILE_START) {
            match &mut self.file {
                // A file that turns into a link, or back, is deleted and
                // then added under the same line: one file, kept whole.
                Some(file) if file.start == line => file.in_text = false,
                Some(_) | None => {
                    self.end_file();
                    self.file = Some(File::new(line.clone()));
                }
            }
        }
        if let Some(file) = &mut self.file {
            file.read(&line);
            if !self.over {
                self.patch.extend_from_slice(&line);
                if self.patch.len() as u64 > self.limit {
                    self.patch.truncate(self.whole);
                    self.over = true;
                }
            }
        }
        // Its room serves the next line.
        line.clear();
        self.line = line;
    }

    fn end_file(&mut self) {
        let Some(file) = self.file.take() else {
            return;
        };
        self.files += 1;
        if self.over {
            self.name(LeftOutFile::new(
                file.path,
                file.additions,
                file.deletions,
                LeftOutWhy::Limit,
            ));
        } else {
            self.whole = self.patch.len();
        }
    }

    fn name(&mut self, file: LeftOutFile) {
        let named = serde_json::to_vec(&file).map_or(0, |json| json.len() + 1);
        if self.named + named <= NAMED_MAX_BYTES {
            self.named += named;
            self.left_out.push(file);
        }
    }
}

impl File {
    fn new(start: Vec<u8>) -> Self {
        Self {
            path: name(&start[FILE_START.len()..]),
            start,
            in_text: false,
            additions: 0,
            deletions: 0,
        }
    }

    fn read(&mut self, line: &[u8]) {
        if self.in_text {
            match line.first() {
                Some(b'+') => self.additions += 1,
                Some(b'-') => self.deletions += 1,
                _ => {}
            }
        } else if line.starts_with(b"@@ ") {
            self.in_text = true;
        } else if let Some(path) = renamed_to(line) {
            self.path = path;
        }
    }
}

#[cfg(test)]
#[path = "patch_tests.rs"]
mod tests;
