use std::{ffi::OsString, path::Path};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScoopInstallScope {
    User,
    Global,
}

#[derive(Default)]
pub struct ScoopRoots {
    pub user: Option<String>,
    pub global: Option<String>,
}

impl ScoopRoots {
    pub fn from_vars(user: Option<OsString>, global: Option<OsString>) -> Self {
        Self {
            user: user.and_then(|value| value.into_string().ok()),
            global: global.and_then(|value| value.into_string().ok()),
        }
    }
}

pub fn scoop_install_scope(path: &Path) -> Option<ScoopInstallScope> {
    let roots = ScoopRoots::from_vars(std::env::var_os("SCOOP"), std::env::var_os("SCOOP_GLOBAL"));
    scoop_install_scope_for_path(path, &roots)
}

pub fn scoop_install_scope_for_path(path: &Path, roots: &ScoopRoots) -> Option<ScoopInstallScope> {
    let lower = normalized_scoop_path(&path.to_string_lossy());
    // Configured roots need not contain a directory literally named `scoop`.
    // Prefer global when both variables name the same root.
    for (root, scope) in [
        (roots.global.as_deref(), ScoopInstallScope::Global),
        (roots.user.as_deref(), ScoopInstallScope::User),
    ] {
        let Some(root) = root else { continue };
        let root = normalized_scoop_path(root);
        let root = root.trim_end_matches('/');
        if !root.is_empty()
            && lower
                .strip_prefix(&format!("{root}/"))
                .is_some_and(is_scoop_rho_entry)
        {
            return Some(scope);
        }
    }
    // Retain default-layout detection when the launching shell lacks Scoop's
    // environment variables, but require the actual package or shim layout.
    let (root, entry) = lower.rsplit_once("/scoop/")?;
    if !is_scoop_rho_entry(entry) {
        return None;
    }
    Some(if root.ends_with("/programdata") {
        ScoopInstallScope::Global
    } else {
        ScoopInstallScope::User
    })
}

/// `value`, a path, as Scoop paths compare: lowercase, with `/` between
/// its parts and without the `\\?\` prefix `canonicalize` adds.
pub fn normalized_scoop_path(value: &str) -> String {
    let lower = value.replace('\\', "/").to_ascii_lowercase();
    if let Some(unc) = lower.strip_prefix("//?/unc/") {
        format!("//{unc}")
    } else {
        lower.strip_prefix("//?/").unwrap_or(&lower).to_owned()
    }
}

fn is_scoop_rho_entry(entry: &str) -> bool {
    if matches!(entry, "shims/rho" | "shims/rho.exe") {
        return true;
    }
    let Some((version, binary)) = entry
        .strip_prefix("apps/rho/")
        .and_then(|entry| entry.split_once('/'))
    else {
        return false;
    };
    !matches!(version, "" | "." | "..") && matches!(binary, "rho" | "rho.exe")
}
