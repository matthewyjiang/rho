//! Whether Claude Code's sign-in can be checked for nobody in particular:
//! only where the check leaves the stored sign-in as it is and asks nobody
//! for a password. What cannot be told counts against it.
//!
//! Measured with Claude Code 2.1.355: settings in each of
//! [`ManagedPlaces::of_this_system`], but for WSL's folder, which is from its
//! documentation, won over the check's own and undid its blocked network. With
//! a locked Keychain macOS asked for its password, and the check then said
//! signed out, whatever was stored.

use std::{
    io::ErrorKind,
    path::{Path, PathBuf},
};

use crate::ambient::Ambient;

/// Where an administrator manages Claude Code's settings.
#[derive(Default)]
pub(super) struct ManagedPlaces {
    /// Folders of a `managed-settings.json` and a `managed-settings.d`.
    pub(super) folders: Vec<PathBuf>,
    /// macOS's folder of managed preferences, with one folder in it for each
    /// user's.
    pub(super) preferences: Option<PathBuf>,
    /// The Windows registry key of the policy, under the machine's and the
    /// user's root.
    pub(super) registry_key: Option<String>,
}

impl ManagedPlaces {
    /// Where they are on this system; `None` on one the check was not
    /// measured on.
    pub(super) fn of_this_system() -> Option<Self> {
        if cfg!(windows) {
            Some(Self {
                folders: vec![r"C:\Program Files\ClaudeCode".into()],
                registry_key: Some(r"SOFTWARE\Policies\ClaudeCode".to_owned()),
                ..Self::default()
            })
        } else if cfg!(target_os = "macos") {
            Some(Self {
                folders: vec!["/Library/Application Support/ClaudeCode".into()],
                preferences: Some("/Library/Managed Preferences".into()),
                ..Self::default()
            })
        } else if cfg!(target_os = "linux") {
            // Inside WSL the policy of Windows may apply too.
            Some(Self {
                folders: vec![
                    "/etc/claude-code".into(),
                    "/mnt/c/Program Files/ClaudeCode".into(),
                ],
                ..Self::default()
            })
        } else {
            None
        }
    }

    /// Whether settings that may win over the check's own apply to a run in
    /// `environment`: an administrator's here, or at the path a variable
    /// names instead, or an organization's, which Claude Code keeps in its
    /// own folder. The last two were not seen to win, but they are Claude
    /// Code's names for more of the same kind.
    pub(super) fn may_apply(&self, environment: &Ambient) -> bool {
        let set = |name| environment.read_os(name).filter(|value| !value.is_empty());
        let own_folder = set("CLAUDE_CONFIG_DIR")
            .map(PathBuf::from)
            .or_else(|| Some(home(environment)?.join(".claude")));
        set("CLAUDE_CODE_MANAGED_SETTINGS_PATH").is_some()
            || set("CLAUDE_CODE_REMOTE_SETTINGS_PATH").is_some()
            || self.folders.iter().any(|folder| {
                may_exist(&folder.join("managed-settings.json"))
                    || may_exist(&folder.join("managed-settings.d"))
            })
            || self.preferences.as_deref().is_some_and(has_preferences)
            || self.registry_key.as_deref().is_some_and(has_policy)
            || own_folder.is_none_or(|folder| may_exist(&folder.join("remote-settings.json")))
    }
}

/// The user's home folder, as Claude Code run in `environment` finds it.
pub(super) fn home(environment: &Ambient) -> Option<PathBuf> {
    let name = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    environment
        .read_os(name)
        .filter(|home| !home.is_empty())
        .map(PathBuf::from)
}

/// Whether something is at `path`, or cannot be ruled out.
fn may_exist(path: &Path) -> bool {
    !std::fs::symlink_metadata(path).is_err_and(|error| error.kind() == ErrorKind::NotFound)
}

/// Whether the managed preferences in `folder` hold any for Claude Code,
/// whichever user's.
fn has_preferences(folder: &Path) -> bool {
    const NAME: &str = "com.anthropic.claudecode.plist";
    let users = match std::fs::read_dir(folder) {
        Ok(users) => users,
        Err(error) => return error.kind() != ErrorKind::NotFound,
    };
    may_exist(&folder.join(NAME))
        || users.into_iter().any(|user| match user {
            // A preferences file is no folder, so nothing is in it.
            Ok(user) => {
                !user.file_type().is_ok_and(|kind| kind.is_file())
                    && may_exist(&user.path().join(NAME))
            }
            Err(_) => true,
        })
}

/// Whether the registry key `key` holds a policy's `Settings`.
#[cfg(windows)]
fn has_policy(key: &str) -> bool {
    use windows_sys::Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND},
        System::Registry::{RegGetValueW, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_ANY},
    };

    let key = wide(key);
    let value = wide("Settings");
    [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER]
        .into_iter()
        .any(|root| {
            // SAFETY: both names end in a NUL and outlive the call. With
            // null out-pointers it only looks the value up.
            let status = unsafe {
                RegGetValueW(
                    root,
                    key.as_ptr(),
                    value.as_ptr(),
                    RRF_RT_ANY,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            };
            !matches!(status, ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND)
        })
}

#[cfg(windows)]
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// Only Windows has a registry.
#[cfg(not(windows))]
fn has_policy(_key: &str) -> bool {
    false
}

/// Whether the store Claude Code keeps its sign-in in opens without asking
/// for a password: on macOS, whether the default Keychain is unlocked. This
/// asks for none itself, as `security show-keychain-info` does.
#[cfg(target_os = "macos")]
pub(super) fn store_is_open() -> bool {
    // `Security/SecKeychain.h`.
    #[link(name = "Security", kind = "framework")]
    extern "C" {
        fn SecKeychainGetStatus(keychain: *const std::ffi::c_void, status: *mut u32) -> i32;
    }
    const UNLOCKED: u32 = 1;

    let mut keychain = 0;
    // SAFETY: a null keychain is the default one, and the out-pointer is
    // valid for writes for the call's duration, which does not keep it.
    let status = unsafe { SecKeychainGetStatus(std::ptr::null(), &mut keychain) };
    if status != 0 {
        tracing::debug!(target: "rho_coding_agent::claude_runtime::unattended", status, "SecKeychainGetStatus failed");
    }
    status == 0 && keychain & UNLOCKED != 0
}

#[cfg(not(target_os = "macos"))]
pub(super) fn store_is_open() -> bool {
    true
}

#[cfg(test)]
#[path = "unattended_tests.rs"]
mod tests;
