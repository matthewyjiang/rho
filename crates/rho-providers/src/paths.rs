use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

/// Returns the user's home directory using platform-appropriate environment variables.
pub(crate) fn home_dir() -> Option<PathBuf> {
    home_dir_from_env(|name| std::env::var_os(name))
}

fn home_dir_from_env(mut var: impl FnMut(&str) -> Option<OsString>) -> Option<PathBuf> {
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

/// Returns the Rho data root, honoring the `RHO_HOME` override.
pub(crate) fn rho_dir() -> anyhow::Result<PathBuf> {
    rho_dir_from_env(|name| std::env::var_os(name))
}

fn rho_dir_from_env(mut var: impl FnMut(&str) -> Option<OsString>) -> anyhow::Result<PathBuf> {
    if let Some(root) = var("RHO_HOME").filter(|value| !value.is_empty()) {
        return Ok(PathBuf::from(root));
    }
    let home = home_dir_from_env(&mut var)
        .ok_or_else(|| anyhow::anyhow!("could not determine home directory"))?;
    Ok(home.join(".rho"))
}

/// What Rho keeps in `state/` of its home, and moves there from the top of an
/// older one. Everything else that is Rho's own follows.
#[doc(hidden)]
pub const KEPT_IN_STATE: [&str; 8] = [
    "cache",
    "cliproxyapi-monitor",
    "cliproxyapi-monitor.epoch",
    "cliproxyapi-monitor.pending",
    "locks",
    "logs",
    "plugins.toml",
    "tui",
];

/// Where the Rho home `rho_home` keeps `name`, a file or folder that is Rho's
/// own: in `state/`, unless an older Rho left it at the top and none moved it
/// yet. Ask for it at each use rather than keep the answer.
#[doc(hidden)]
pub fn state_path(rho_home: &Path, name: &str) -> PathBuf {
    let moved = rho_home.join("state").join(name);
    let old = rho_home.join(name);
    if moved.exists() || (KEPT_IN_STATE.contains(&name) && !old.exists()) {
        moved
    } else {
        old
    }
}

/// The Rho home that keeps `folder`, a [`state_path`] of it. The lock tells
/// `state/` from a home that is itself named `state`.
#[doc(hidden)]
pub fn home_of(folder: &Path) -> Option<&Path> {
    let above = folder.parent()?;
    if above.join("home.lock").exists() {
        above.parent()
    } else {
        Some(above)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(entries: &[(&str, &str)], name: &str) -> Option<OsString> {
        entries
            .iter()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| OsString::from(value))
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

    // Covers: where Rho 4.0 moved the sessions, `state` passes for the home,
    // so a bot's session is taken for an ordinary one; or a home that is
    // named `state` itself is not found.
    // Owner: pure unit
    #[test]
    fn a_home_is_found_from_what_it_keeps() {
        let temp = tempfile::tempdir().unwrap();
        let named_state = temp.path().join("state");
        let moved = temp.path().join("moved");
        for home in [&named_state, &moved] {
            std::fs::create_dir_all(home.join("sessions")).unwrap();
            assert_eq!(home_of(&state_path(home, "sessions")), Some(&**home));
        }

        std::fs::create_dir(moved.join("state")).unwrap();
        std::fs::write(moved.join("state/home.lock"), "").unwrap();
        std::fs::rename(moved.join("sessions"), moved.join("state/sessions")).unwrap();
        assert_eq!(home_of(&state_path(&moved, "sessions")), Some(&*moved));
    }

    #[test]
    fn uses_home_when_set() {
        assert_eq!(
            home_dir_from_env(|name| env(&[("HOME", "/home/rho")], name)),
            Some(PathBuf::from("/home/rho"))
        );
    }

    #[cfg(windows)]
    #[test]
    fn falls_back_to_userprofile_on_windows() {
        assert_eq!(
            home_dir_from_env(|name| env(&[("USERPROFILE", r"C:\Users\rho")], name)),
            Some(PathBuf::from(r"C:\Users\rho"))
        );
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
