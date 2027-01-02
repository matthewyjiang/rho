use std::{
    ffi::{OsStr, OsString},
    path::{Component, Path, PathBuf, Prefix},
};

/// The longest path Windows takes without the verbatim prefix (`MAX_PATH`),
/// in UTF-16 units, counting the terminator.
pub const MAX_PLAIN_PATH: usize = 260;

/// `path` without the Windows verbatim prefix of a drive, when the path
/// means the same without it: Windows parses a plain path, so a long one, a
/// device name such as `NUL`, and a name ending in a dot or a space would
/// then name something else. No path has that prefix on other platforms.
pub fn without_verbatim_prefix(path: PathBuf) -> PathBuf {
    let mut components = path.components();
    let Some(Component::Prefix(prefix)) = components.next() else {
        return path;
    };
    let Prefix::VerbatimDisk(drive) = prefix.kind() else {
        return path;
    };
    let rest = components.as_path();
    let parses_as_written = rest.components().all(|component| match component {
        Component::RootDir => true,
        Component::Normal(name) => is_plain_windows_name(name),
        Component::Prefix(_) | Component::CurDir | Component::ParentDir => false,
    });
    let mut plain = OsString::from(format!("{}:", char::from(drive)));
    plain.push(rest);
    // Windows counts UTF-16 units, which a lossy conversion keeps: it puts
    // one unit where an unpaired surrogate was.
    let units = plain.to_string_lossy().encode_utf16().count();
    if parses_as_written && units < MAX_PLAIN_PATH {
        PathBuf::from(plain)
    } else {
        path
    }
}

/// Whether Windows takes `name` as written in a plain path: it is no DOS
/// device name, with or without an extension, and ends in neither a dot nor
/// a space.
pub fn is_plain_windows_name(name: &OsStr) -> bool {
    let Some(name) = name.to_str() else {
        // Not Unicode, so none of the ASCII names below.
        return true;
    };
    let stem = name.split('.').next().unwrap_or(name).trim_end();
    let device = ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"]
        .iter()
        .any(|device| stem.eq_ignore_ascii_case(device))
        || (stem.len() == 4
            && stem.ends_with(|digit: char| digit.is_ascii_digit())
            && ["COM", "LPT"].iter().any(|port| {
                stem.get(..3)
                    .is_some_and(|stem| stem.eq_ignore_ascii_case(port))
            }));
    !device && !name.ends_with(['.', ' '])
}

/// Renders paths consistently in user-facing text and structured output.
pub fn display(path: &Path) -> String {
    let rendered = path.to_string_lossy();
    #[cfg(windows)]
    {
        rendered.replace('\\', "/")
    }
    #[cfg(not(windows))]
    {
        rendered.into_owned()
    }
}

/// Returns the user's home directory using platform-appropriate environment variables.
pub fn home_dir() -> Option<PathBuf> {
    home_dir_from_env(|name| std::env::var_os(name))
}

/// [`home_dir`] in the environment `var` reads, by name.
pub fn home_dir_from_env(mut var: impl FnMut(&str) -> Option<OsString>) -> Option<PathBuf> {
    if let Some(home) = var("HOME").filter(|value| !value.is_empty()) {
        return Some(PathBuf::from(home));
    }

    #[cfg(windows)]
    {
        if let Some(profile) = var("USERPROFILE").filter(|value| !value.is_empty()) {
            return Some(PathBuf::from(profile));
        }

        if let (Some(drive), Some(path)) = (
            var("HOMEDRIVE").filter(|value| !value.is_empty()),
            var("HOMEPATH").filter(|value| !value.is_empty()),
        ) {
            let mut home = PathBuf::from(drive);
            home.push(path);
            return Some(home);
        }
    }

    None
}

pub use rho_providers::paths::{home_of, state_path};

pub fn rho_dir() -> anyhow::Result<PathBuf> {
    rho_dir_from_env(|name| std::env::var_os(name))
}

/// This process's rho home, as the daemon's spawner pins it: canonical, so
/// it names the same directory from a child's working directory, and created
/// first when it is missing. `None` when it does not resolve; only a nested
/// `rho` reads it, so that keeps no child from starting.
pub fn rho_home() -> Option<PathBuf> {
    rho_dir()
        .ok()
        .and_then(|home| rho_host_process::child_env::real_home(&home).ok())
}

/// Rho's own copy of Claude Code's adapter, an npm prefix:
/// `$RHO_HOME/runtimes/claude-agent-acp` or `~/.rho/runtimes/claude-agent-acp`.
pub fn claude_adapter_dir(rho_home: &Path) -> PathBuf {
    state_path(rho_home, "runtimes").join("claude-agent-acp")
}

fn rho_dir_from_env(mut var: impl FnMut(&str) -> Option<OsString>) -> anyhow::Result<PathBuf> {
    if let Some(root) = var("RHO_HOME").filter(|value| !value.is_empty()) {
        return Ok(PathBuf::from(root));
    }
    home_dir_from_env(var)
        .map(|home| home.join(".rho"))
        .ok_or_else(|| anyhow::anyhow!("could not determine home directory"))
}

use std::{fs, io};
/// `path` resolved to the one name of its file, in the form people and other
/// programs write a path.
///
/// On Windows [`fs::canonicalize`] answers with a verbatim path,
/// `\\?\C:\dir`, which `cmd.exe` refuses as a working directory and
/// which is not the name [`std::env::current_dir`] gives the same directory.
/// This gives `C:\dir` wherever that names the same file.
pub fn canonicalize(path: &Path) -> io::Result<PathBuf> {
    fs::canonicalize(path).map(without_verbatim_prefix)
}

/// The daemon's state directory under `rho_home`.
pub fn daemon_state_dir(rho_home: &Path) -> PathBuf {
    state_path(rho_home, "daemon")
}

/// The last component of `path`, which names a workspace well enough.
pub fn dir_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

/// `folder`, from `~` when it is under `home`.
pub fn shown_folder(folder: &Path, home: Option<&Path>) -> String {
    match home.and_then(|home| folder.strip_prefix(home).ok()) {
        Some(under) if under.as_os_str().is_empty() => "~".to_owned(),
        Some(under) => format!("~/{}", under.display()),
        None => folder.display().to_string(),
    }
}

/// Whether `path`, one of this machine's, is absolute and names no `..`: one
/// stepping up would read as under a folder it leaves. (A `.` is no step:
/// [`Path::components`] drops it, or keeps it as [`Component::CurDir`]
/// after a Windows verbatim `\\?\` prefix, under which `/` separates
/// nothing either.) For another machine's, see [`may_be_plain_absolute`].
pub fn is_plain_absolute(path: &Path) -> bool {
    path.is_absolute()
        && !path
            .components()
            .any(|component| matches!(component, Component::ParentDir))
}

/// Whether `path` can be absolute with no `..` on another machine, whose
/// system this one need not share: it starts at `/`, at a Windows drive's
/// root, or as a Windows share does. It goes by how `path` is written, the
/// same on every platform; only that machine can say whether it is a folder
/// there.
pub fn may_be_plain_absolute(path: &Path) -> bool {
    let bytes = path.as_os_str().as_encoded_bytes();
    (matches!(bytes, [b'/', ..] | [b'\\', b'\\', ..]) || starts_at_a_drive(path))
        && bytes
            .split(|byte| matches!(byte, b'/' | b'\\'))
            .all(|name| name != b"..")
}

/// Whether `path` is written from a Windows drive's root, as `C:\dir` is.
fn starts_at_a_drive(path: &Path) -> bool {
    matches!(
        path.as_os_str().as_encoded_bytes(),
        [drive, b':', b'/' | b'\\', ..] if drive.is_ascii_alphabetic()
    )
}

/// Whether `path` is `root` or a path beneath it, whichever way each is
/// written. See [`same`].
pub fn is_within(path: &Path, root: &Path) -> bool {
    comparable(path).starts_with(comparable(root))
}

/// Whether `left` and `right` are one path written two ways.
///
/// Windows writes `C:\dir` three ways in this crate: as a person does,
/// `\\?\C:\dir` as [`fs::canonicalize`] answers, and `//?/C:/dir`, that
/// answer through [`display`]. [`Path`] compares the three as different
/// drives. Other platforms write a path one way, and compare a linked
/// Windows machine's `C:\dir` as `C:/dir`.
pub fn same(left: &Path, right: &Path) -> bool {
    comparable(left) == comparable(right)
}

/// `path` on the plain drive its verbatim prefix names, for comparing and
/// not for opening: unlike [`without_verbatim_prefix`] this drops the prefix
/// from a path only the prefix makes valid. Where paths have no drives, a
/// linked Windows machine's is written with `/`, its drive in upper case.
fn comparable(path: &Path) -> PathBuf {
    let mut components = path.components();
    let Some(Component::Prefix(prefix)) = components.next() else {
        // Only Windows reads a prefix: elsewhere this is a linked machine's
        // path, which would read as one name.
        let written = path.to_string_lossy();
        let plain = written.strip_prefix(r"\\?\").unwrap_or(&written);
        if starts_at_a_drive(Path::new(plain)) {
            let mut slashed = plain.replace('\\', "/");
            slashed[..1].make_ascii_uppercase();
            return PathBuf::from(slashed);
        }
        return path.to_path_buf();
    };
    let drive = match prefix.kind() {
        Prefix::VerbatimDisk(drive) => drive,
        // `//?/C:`: a slash does not spell the verbatim prefix, so this
        // parses as the share `C:` of a server `?`, which names no server.
        Prefix::UNC(server, share) if server == "?" => match share.as_encoded_bytes() {
            [drive, b':'] => *drive,
            _ => return path.to_path_buf(),
        },
        Prefix::Verbatim(_)
        | Prefix::VerbatimUNC(..)
        | Prefix::DeviceNS(_)
        | Prefix::UNC(..)
        | Prefix::Disk(_) => return path.to_path_buf(),
    };
    let mut plain = OsString::from(format!("{}:", char::from(drive)));
    plain.push(components.as_path());
    PathBuf::from(plain)
}

/// The rho home's folder that holds a folder for each lead.
pub const LEADS: &str = "leads";

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    fn env(vars: &[(&str, &str)], name: &str) -> Option<OsString> {
        vars.iter()
            .find_map(|(key, value)| (*key == name).then(|| OsString::from(value)))
    }

    #[test]
    fn rho_home_overrides_default_data_root() {
        assert_eq!(
            rho_dir_from_env(|name| env(
                &[("RHO_HOME", "/var/lib/rho"), ("HOME", "/home/rho")],
                name
            ))
            .unwrap(),
            PathBuf::from("/var/lib/rho")
        );
    }

    #[test]
    fn uses_home_when_set() {
        assert_eq!(
            home_dir_from_env(|name| env(&[("HOME", "/home/rho")], name)),
            Some(PathBuf::from("/home/rho"))
        );
    }

    // Covers: home resolution falls back to the Windows profile variables when
    // HOME is unset
    // Owner: path resolution
    #[cfg(windows)]
    #[test]
    fn falls_back_to_windows_profile_variables() {
        for vars in [
            &[("USERPROFILE", r"C:\Users\rho")][..],
            &[("HOMEDRIVE", "C:"), ("HOMEPATH", r"\Users\rho")][..],
        ] {
            assert_eq!(
                home_dir_from_env(|name| env(vars, name)),
                Some(PathBuf::from(r"C:\Users\rho")),
                "{vars:?}"
            );
        }
    }

    #[cfg(not(windows))]
    #[test]
    fn does_not_use_windows_fallbacks_on_unix() {
        assert_eq!(
            home_dir_from_env(|name| env(&[("USERPROFILE", r"C:\Users\rho")], name)),
            None
        );
    }
}
