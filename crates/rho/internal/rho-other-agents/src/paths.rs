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

pub fn rho_dir() -> anyhow::Result<PathBuf> {
    rho_dir_from_env(|name| std::env::var_os(name))
}

/// Rho's own copy of Claude Code's adapter, an npm prefix:
/// `$RHO_HOME/runtimes/claude-agent-acp` or `~/.rho/runtimes/claude-agent-acp`.
pub fn claude_adapter_dir(rho_home: &Path) -> PathBuf {
    rho_home.join("runtimes").join("claude-agent-acp")
}

fn rho_dir_from_env(mut var: impl FnMut(&str) -> Option<OsString>) -> anyhow::Result<PathBuf> {
    if let Some(root) = var("RHO_HOME").filter(|value| !value.is_empty()) {
        return Ok(PathBuf::from(root));
    }
    home_dir_from_env(var)
        .map(|home| home.join(".rho"))
        .ok_or_else(|| anyhow::anyhow!("could not determine home directory"))
}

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
