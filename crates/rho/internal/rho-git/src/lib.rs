use std::path::Path;

pub mod git;

/// The closest folder at or above `cwd` with a `.git`.
pub fn git_root(cwd: &Path) -> Option<&Path> {
    cwd.ancestors().find(|dir| dir.join(".git").exists())
}

pub mod checkout;
