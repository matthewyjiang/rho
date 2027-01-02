//! Which folders the bot may be let read. What it reads can end up in the
//! channel, and Rho's own folder holds the credentials, every transcript
//! and the bot's record.

use std::path::{Path, PathBuf};

use rho_other_agents::paths::{canonicalize, home_dir, is_within, shown_folder, LEADS};

/// `path` as it really is, symlinks followed, if the bot may be let read it.
/// `rho_home` is already so.
///
/// # Errors
///
/// Why not, for the person.
pub(super) fn readable(path: &Path, rho_home: &Path) -> Result<PathBuf, String> {
    let shown = shown_folder(path, home_dir().as_deref());
    if !path.is_absolute() {
        return Err(format!("{shown} is not a full path"));
    }
    let real = canonicalize(path).map_err(|error| format!("could not open {shown}: {error}"))?;
    if !real.is_dir() {
        return Err(format!("{shown} is not a folder"));
    }
    let home = home_dir().map(|home| canonicalize(&home).unwrap_or(home));
    let holds_home = home.is_some_and(|home| is_within(&home, &real));
    if holds_home || real.parent().is_none() {
        return Err(format!("{shown} holds a whole home folder or drive"));
    }
    if is_within(rho_home, &real) {
        return Err(format!(
            "{shown} is or holds Rho's own folder, with its sign-ins and transcripts"
        ));
    }
    if is_within(&real, rho_home)
        && !is_lead(&real, rho_home)
        && !is_child_of(&real, &rho_home.join("projects"))
    {
        return Err(format!(
            "{shown} is in Rho's own folder; choose a single lead or project folder there"
        ));
    }
    Ok(real)
}

/// Whether `folder` is one lead's own, in `rho_home`. Both are resolved.
pub(super) fn is_lead(folder: &Path, rho_home: &Path) -> bool {
    is_child_of(folder, &rho_home.join(LEADS))
}

/// Rho 4.0 moves `root` and leaves a link.
fn is_child_of(folder: &Path, root: &Path) -> bool {
    let root = canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    folder
        .parent()
        .is_some_and(|parent| rho_other_agents::paths::same(parent, &root))
}

#[cfg(test)]
#[path = "folders_tests.rs"]
mod tests;
