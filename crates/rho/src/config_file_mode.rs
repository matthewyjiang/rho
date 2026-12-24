//! The permission mode a settings file's text names, for
//! [`crate::settled_file`].

use super::{load::check_loads, ConfigDocument};
use crate::permission::PermissionMode;

/// What a settings file's text says of the permission mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FileMode {
    /// Nothing, but it does not load either: the mode may be what is wrong
    /// with it, as a mistyped key.
    Unreadable,
    /// Nothing, so sessions open in the default mode.
    Unset,
    /// It names the default mode.
    Default,
    /// It names another one, all of which are stricter.
    Stricter,
}

pub(crate) fn permission_mode_in(text: &[u8]) -> FileMode {
    let doc = std::str::from_utf8(text).ok().map(ConfigDocument::parse);
    let Some(Ok(doc)) = doc else {
        return FileMode::Unreadable;
    };
    // Where rho 2.x also kept it, for a file not upgraded yet.
    let mode = doc
        .get("behavior.permission_mode")
        .or_else(|| doc.get("permission_mode"));
    match mode {
        None if check_loads(&doc).is_err() => FileMode::Unreadable,
        None => FileMode::Unset,
        Some(mode) if mode.as_str() == Some(PermissionMode::default().as_str()) => {
            FileMode::Default
        }
        Some(_) => FileMode::Stricter,
    }
}
