//! Which paths name a network share or a device by the way they are written.
//! Only Windows writes either into the path itself.

use std::path::Path;

/// Whether `path` names a network share or a device, not a file on this
/// machine's drives. WSL's shares are on this machine.
pub(super) fn is_network_path(path: &Path) -> bool {
    cfg!(windows) && Place::of(&path.to_string_lossy()) != Place::Local
}

/// Whether `path` is `root` or beneath it on the same share, whichever way
/// each is written: `\\server\share`, or `\\?\UNC\server\share` as
/// canonicalizing answers.
pub(super) fn is_within_share(path: &Path, root: &Path) -> bool {
    let (path, root) = (path.to_string_lossy(), root.to_string_lossy());
    let (Place::Share(path), Place::Share(root)) = (Place::of(&path), Place::of(&root)) else {
        return false;
    };
    path.len() >= root.len()
        && path
            .iter()
            .zip(&root)
            .all(|(name, root)| name.eq_ignore_ascii_case(root))
}

/// Where a Windows path leads.
#[derive(Debug, PartialEq, Eq)]
enum Place<'a> {
    /// This machine's drives or WSL, or a path that names neither a share nor
    /// a device.
    Local,
    /// The server, the share, and the names below, each `..` followed.
    Share(Vec<&'a str>),
    /// A device other than a drive, or a `..` that may lead to one.
    Device,
}

impl<'a> Place<'a> {
    fn of(path: &'a str) -> Self {
        // After exactly `\\?\`, Windows takes a `/` as part of a name.
        let verbatim = path.starts_with(r"\\?\");
        let is_separator = |character| character == '\\' || (character == '/' && !verbatim);
        let Some(rest) = path
            .strip_prefix(is_separator)
            .and_then(|path| path.strip_prefix(is_separator))
        else {
            return Self::Local;
        };
        let mut parts = rest.split(is_separator).peekable();
        // `\\?\` and `\\.\` lead to every device, a share's under `UNC`.
        let in_devices = parts.next_if(|part| matches!(*part, "?" | ".")).is_some();
        let mut parts = parts.filter(|part| !matches!(*part, "" | "."));
        let on_drive = in_devices
            && match parts.next() {
                Some(device) if is_drive(device) => true,
                Some(device) if device.eq_ignore_ascii_case("UNC") => false,
                _ => return Self::Device,
            };
        // The names no `..` climbs past: a share's server and its own.
        let base = if on_drive { 0 } else { 2 };
        let mut names = Vec::new();
        for part in parts {
            if part != ".." {
                names.push(part);
            } else if names.len() > base {
                names.pop();
            } else if in_devices {
                return Self::Device;
            }
        }
        let in_wsl = names.first().is_some_and(|server| {
            ["wsl.localhost", "wsl$"]
                .iter()
                .any(|wsl| server.eq_ignore_ascii_case(wsl))
        });
        if on_drive || in_wsl {
            Self::Local
        } else {
            Self::Share(names)
        }
    }
}

/// Whether `name` is a drive, such as `C:`.
fn is_drive(name: &str) -> bool {
    matches!(name.as_bytes(), [letter, b':'] if letter.is_ascii_alphabetic())
}

#[cfg(test)]
#[path = "network_tests.rs"]
mod tests;
