//! How the session index spells transcript paths.
//!
//! One Rho home can be reached under several names, such as a symlinked
//! `~/.rho`: the daemon Rho starts runs under the home's canonical path,
//! other commands under the path as written. Rows compare by path, so they
//! hold one spelling, and each process reads them back in its own. The
//! search index, which follows these rows, holds the same one.

use std::{
    borrow::Cow,
    path::{Path, PathBuf},
};

/// The two names of one session root.
#[derive(Debug)]
pub(in crate::session) struct RootSpelling {
    /// As this process was given it, which every path outside the index uses.
    own: PathBuf,
    /// As the index's rows hold it, the same in every process.
    stored: PathBuf,
}

impl RootSpelling {
    /// The spellings of session root `own`, which must exist to have two.
    pub(in crate::session) fn of(own: &Path) -> Self {
        // [`std::fs::canonicalize`]'s form, on Windows too: a daemon Rho
        // starts has always written it, and no verbatim prefix leaves the
        // index, as paths are read back in `own`'s form. Rows are text, so
        // a name that is not Unicode could not be read back.
        let stored = own
            .canonicalize()
            .ok()
            .filter(|canonical| canonical.to_str().is_some())
            .unwrap_or_else(|| own.to_owned());
        Self {
            own: own.to_owned(),
            stored,
        }
    }

    /// The session root as rows spell it.
    pub(in crate::session) fn stored_root(&self) -> &Path {
        &self.stored
    }

    /// `path`, in this process's spelling, as a row holds it.
    pub(in crate::session) fn to_stored<'p>(&self, path: &'p Path) -> Cow<'p, Path> {
        respell(path, &self.own, &self.stored)
    }

    /// A row's `path` in this process's spelling. One under neither name,
    /// which an older Rho wrote, is left for the next reconciliation.
    pub(super) fn to_own(&self, path: String) -> PathBuf {
        respell(Path::new(&path), &self.stored, &self.own).into_owned()
    }
}

fn respell<'p>(path: &'p Path, from: &Path, to: &Path) -> Cow<'p, Path> {
    // As text, since rows compare as text: [`Path`] takes `a//b` for `a/b`.
    if from.as_os_str() == to.as_os_str() {
        return Cow::Borrowed(path);
    }
    match path.strip_prefix(from) {
        Ok(relative) => Cow::Owned(to.join(relative)),
        Err(_) => Cow::Borrowed(path),
    }
}
